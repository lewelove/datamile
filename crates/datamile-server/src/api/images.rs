use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use datamile_fs::write_atomic;
use datamile_images::{
    FilterType, ImageError, ImageWireFormat, MAX_IMAGE_DIMENSION, derivative_filename,
    master_dir, master_path, parse_filter, parse_fit_mode, parse_wire_format,
    read_master_dimension, render_derivative_from_master, write_master_at_size,
    write_master_qoi,
};
use serde::Deserialize;

use super::error_response;
use crate::state::{ImageClaim, ImageTaskGuard, ServerState};

#[derive(Deserialize)]
pub(crate) struct ImageQuery {
    pub size: Option<u32>,
    pub filter: Option<String>,
    pub quality: Option<u8>,
    pub cache: Option<bool>,
}

/// What one request wants done with the derivative file on disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CacheMode {
    /// Serve a warm file, but keep a miss in memory. A viewport size that no
    /// other request asks for again then leaves no file behind.
    #[default]
    ReadOnly,
    /// Save a miss on disk, so later requests for the same file are warm.
    Persist,
}

impl CacheMode {
    /// The `?cache=` flag: only `true` asks for a disk write.
    fn from_flag(flag: Option<bool>) -> Self {
        if flag.unwrap_or(false) {
            Self::Persist
        } else {
            Self::ReadOnly
        }
    }
}

/// Whether `path` is on disk, asked off the async worker.
///
/// `NotFound` is a plain "no". Any other failure means the image store cannot be
/// read, which is a server error: answering `404` would hide it behind a
/// missing image.
async fn exists(path: &StdPath) -> Result<bool, (StatusCode, &'static str)> {
    match tokio::fs::metadata(path).await {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => {
            log::error!("failed to stat '{}': {error}", path.display());
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Image store is unreadable",
            ))
        }
    }
}

async fn ensure_master_image(
    state: &ServerState,
    cache_root: &StdPath,
    address: &str,
) -> Result<PathBuf, (StatusCode, &'static str)> {
    let not_found = (StatusCode::NOT_FOUND, "Image not found");
    let master_qoi = master_path(cache_root, address);

    if exists(&master_qoi).await? {
        return Ok(master_qoi);
    }

    // A prewarm worker or a parallel request may already render this address.
    let guard = match state.images.claim(master_qoi.clone()) {
        Some(ImageClaim::Claimed(guard)) => guard,
        Some(ImageClaim::InFlight(mut rx)) => {
            let _ = rx.wait_for(|done| *done).await;
            return exists(&master_qoi)
                .await?
                .then_some(master_qoi)
                .ok_or(not_found);
        }
        None => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Image task registry unavailable",
            ));
        }
    };

    // The owner may have finished between our check and the claim.
    if exists(&master_qoi).await? {
        return Ok(master_qoi);
    }

    let Some(lookup) = state.image_lookup(address).await else {
        return Err(not_found);
    };

    // Every owner of an address renders identical bytes, so the first source
    // that still exists on disk is as good as any other.
    let mut original_path = None;
    for (_, path) in &lookup.sources {
        if exists(path).await? {
            original_path = Some(path.clone());
            break;
        }
    }
    let Some(original_path) = original_path else {
        return Err(not_found);
    };

    // A missing `edit` in the lock means the master is an untouched copy. When
    // it is present, the lock carries the rendered size, not the box, so render
    // straight to it.
    let render = match lookup.spec.edit.clone() {
        Some(edit) => {
            let Some(fit) = parse_fit_mode(&edit.fit) else {
                log::error!("image '{address}' has unknown fit '{}'", edit.fit);
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Corrupt image edit: unknown fit",
                ));
            };
            let Some(filter) = parse_filter(&edit.filter) else {
                log::error!("image '{address}' has unknown filter '{}'", edit.filter);
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Corrupt image edit: unknown filter",
                ));
            };
            Some((fit, filter, edit.width, edit.height))
        }
        None => None,
    };

    let blob_path_clone = master_qoi.clone();

    // The guard travels with the blocking work: a dropped request must not
    // release the claim while the image is still being rendered.
    let gen_result = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let result = match render {
            Some((fit, filter, width, height)) => write_master_at_size(
                &original_path,
                &blob_path_clone,
                fit,
                filter,
                width,
                height,
            ),
            None => write_master_qoi(&original_path, &blob_path_clone, None),
        };
        result.map_err(|error| master_render_error(&error))
    })
    .await;

    match gen_result {
        Ok(Ok(())) => Ok(master_qoi),
        Ok(Err(error)) => Err(error),
        Err(_) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Image render task failed",
        )),
    }
}

/// Maps one master render failure to the response status and message.
///
/// A missing source is `404`. Every other failure is a server error.
fn master_render_error(error: &ImageError) -> (StatusCode, &'static str) {
    match error {
        ImageError::SourceRead { source, .. }
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            (StatusCode::NOT_FOUND, "Image not found")
        }
        ImageError::Io(_) => {
            log::error!("failed to write an image master: {error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Image cache is not writable",
            )
        }
        ImageError::SourceRead { .. } | ImageError::Decode { .. } => {
            log::error!("failed to read an image source: {error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Image source cannot be read",
            )
        }
        _ => {
            log::error!("failed to render an image master: {error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Image master render failed",
            )
        }
    }
}

/// Splits `target` into the image address and the format extension.
fn parse_target_request(
    target: &str,
) -> Result<(&str, &str), (StatusCode, &'static str)> {
    let Some((address, ext)) = target.rsplit_once('.') else {
        return Err((StatusCode::BAD_REQUEST, "Missing format extension"));
    };

    if address.is_empty() || address.len() > 64 {
        return Err((StatusCode::BAD_REQUEST, "Invalid address"));
    }

    Ok((address, ext))
}

async fn master_dimension(
    master_qoi: PathBuf,
) -> Result<u32, (StatusCode, &'static str)> {
    tokio::task::spawn_blocking(move || read_master_dimension(&master_qoi))
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Image metadata task failed",
            )
        })?
        .map_err(|error| match error {
            ImageError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
                (StatusCode::NOT_FOUND, "Image not found")
            }
            _ => {
                log::error!("failed to read the image master header: {error}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Invalid master image header",
                )
            }
        })
}

/// Smallest and largest JPEG quality the image routes accept.
const JPEG_QUALITY_RANGE: std::ops::RangeInclusive<u8> = 1..=100;

const DEFAULT_JPEG_QUALITY: u8 = 100;

/// One image request after the shared parameter check.
///
/// Both image routes build this through [`validate_image_request`], so the
/// format, `size`, `filter` and `quality` bounds cannot drift between them.
#[derive(Clone, Copy)]
struct ImageRequest {
    wire_format: ImageWireFormat,
    size: Option<u32>,
    filter: FilterType,
    quality: u8,
    cache: CacheMode,
}

impl ImageRequest {
    /// The requested edge size, or the master edge when the request leaves it out.
    fn resolved_size(&self, master_dimension: u32) -> u32 {
        self.size.unwrap_or(master_dimension)
    }
}

/// Checks the raw request values before any render work starts.
///
/// The format must be a known extension, `size` must be in `1..=4096`, the
/// filter must be a known name, and JPEG quality must be in `1..=100`. A
/// missing value takes its default, so the same input always passes or fails
/// the same way.
fn validate_image_request(
    format: &str,
    size: Option<u32>,
    filter: Option<&str>,
    quality: Option<u8>,
    cache: CacheMode,
) -> Result<ImageRequest, (StatusCode, &'static str)> {
    let Some(wire_format) = parse_wire_format(format) else {
        return Err((StatusCode::BAD_REQUEST, "Unsupported image format"));
    };

    let size = match size {
        None => None,
        Some(size) if (1..=MAX_IMAGE_DIMENSION).contains(&size) => Some(size),
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "size must be an integer between 1 and 4096",
            ));
        }
    };

    let filter = match filter {
        None => FilterType::CatmullRom,
        Some(text) => match parse_filter(text) {
            Some(filter) => filter,
            None => return Err((StatusCode::BAD_REQUEST, "Unknown filter")),
        },
    };

    let quality = match wire_format {
        ImageWireFormat::Jpg => match quality {
            None => DEFAULT_JPEG_QUALITY,
            Some(quality) if JPEG_QUALITY_RANGE.contains(&quality) => quality,
            Some(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "quality must be an integer between 1 and 100",
                ));
            }
        },
        _ => DEFAULT_JPEG_QUALITY,
    };

    Ok(ImageRequest {
        wire_format,
        size,
        filter,
        quality,
        cache,
    })
}

/// Cache name and full path of the derivative one request asks for.
///
/// The handler builds the path here before it looks at disk, so the `ETag` and
/// the file it later reads are always the same file.
fn derivative_location(
    cache_root: &StdPath,
    address: &str,
    master_dimension: u32,
    request: ImageRequest,
) -> (String, PathBuf) {
    let size = request.resolved_size(master_dimension);
    let filename = derivative_filename(
        size,
        master_dimension,
        request.filter,
        request.quality,
        request.wire_format,
    );
    let path = master_dir(cache_root, address).join(&filename);

    (filename, path)
}

/// Renders one derivative from the master. Blocking work, called off the async
/// worker.
fn render_derivative_bytes(
    master_qoi: &StdPath,
    master_dimension: u32,
    request: ImageRequest,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    let size = request.resolved_size(master_dimension);

    render_derivative_from_master(
        master_qoi,
        size,
        master_dimension,
        request.filter,
        request.wire_format,
        request.quality,
    )
    .map_err(|error| {
        log::error!("failed to render '{}': {error}", master_qoi.display());
        (StatusCode::INTERNAL_SERVER_ERROR, "Image processing error")
    })
}

/// What one answer carries after the headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResponseBody {
    /// `GET`: the derivative bytes.
    Bytes,
    /// `HEAD`: no bytes at all.
    Headers,
}

impl ResponseBody {
    /// `HEAD` asks for the headers only. Every other method asks for the bytes.
    fn from_method(method: &Method) -> Self {
        if *method == Method::HEAD {
            Self::Headers
        } else {
            Self::Bytes
        }
    }
}

/// The bytes of a warm derivative, or none for a `HEAD` request.
///
/// A `HEAD` answer carries the headers only, so the file is never read.
async fn warm_derivative_bytes(
    path: &StdPath,
    body: ResponseBody,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    if body == ResponseBody::Headers {
        return Ok(Vec::new());
    }

    tokio::fs::read(path).await.map_err(|error| {
        log::error!("failed to read '{}': {error}", path.display());
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Image store is unreadable",
        )
    })
}

/// Renders one derivative in memory and keeps no file.
///
/// The render holds one slot of the image render budget, so a burst of cold
/// requests cannot occupy every blocking thread.
async fn render_in_memory(
    state: &ServerState,
    master_qoi: PathBuf,
    master_dimension: u32,
    request: ImageRequest,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    let permit = state.image_render_permit().await;

    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        render_derivative_bytes(&master_qoi, master_dimension, request)
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Image render task failed",
        )
    })?
}

/// Renders one derivative, writes it to disk atomically and returns its bytes.
///
/// The claim and the render permit travel into the blocking task on purpose: a
/// client that disconnects mid-render must not release the claim while the file
/// is still being written, and the permit keeps the render inside its budget
/// until the last byte is stored.
async fn render_and_store(
    state: &ServerState,
    master_qoi: PathBuf,
    derivative_path: PathBuf,
    master_dimension: u32,
    request: ImageRequest,
    guard: ImageTaskGuard,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    let permit = state.image_render_permit().await;

    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let _permit = permit;
        let encoded = render_derivative_bytes(&master_qoi, master_dimension, request)?;

        write_atomic(&derivative_path, &encoded).map_err(|error| {
            log::error!("failed to write '{}': {error}", derivative_path.display());
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Image cache is not writable",
            )
        })?;

        Ok(encoded)
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Image render task failed",
        )
    })?
}

/// Renders one derivative on disk, or waits for the request that already does.
///
/// Two requests for one file share one render. The first one claims the path in
/// `ImageTaskRegistry` and writes the file; every other one waits for that
/// write and then serves the file. When the owner failed to write, the waiters
/// answer `500` instead of pretending the file is there.
async fn persist_derivative(
    state: &ServerState,
    master_qoi: PathBuf,
    master_dimension: u32,
    derivative_path: PathBuf,
    request: ImageRequest,
    body: ResponseBody,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    let Some(claim) = state.images.claim(derivative_path.clone()) else {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Image task registry unavailable",
        ));
    };

    match claim {
        ImageClaim::Claimed(guard) => {
            let bytes = render_and_store(
                state,
                master_qoi,
                derivative_path,
                master_dimension,
                request,
                guard,
            )
            .await?;

            Ok(if body == ResponseBody::Headers {
                Vec::new()
            } else {
                bytes
            })
        }
        ImageClaim::InFlight(mut rx) => {
            // The file check below decides the answer, not the wait: a failed
            // render also wakes the waiters, and the channel closes only when
            // the whole registry goes away.
            if let Err(error) = rx.wait_for(|done| *done).await {
                log::debug!("image claim closed before the write finished: {error}");
            }

            if !exists(&derivative_path).await? {
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "The image render did not write the derivative",
                ));
            }

            warm_derivative_bytes(&derivative_path, body).await
        }
    }
}

/// Serves one derivative from the warm file, or renders it when it is missing.
///
/// A warm file wins on both cache modes: the bytes on disk are the bytes this
/// request asks for, so rendering them again would only burn CPU. `body` is the
/// `HEAD` case, which skips a disk read and, without `cache=true`, skips the
/// render too.
async fn serve_derivative(
    state: &ServerState,
    master_qoi: PathBuf,
    master_dimension: u32,
    derivative_path: PathBuf,
    request: ImageRequest,
    body: ResponseBody,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    if exists(&derivative_path).await? {
        return warm_derivative_bytes(&derivative_path, body).await;
    }

    match request.cache {
        CacheMode::Persist => {
            persist_derivative(
                state,
                master_qoi,
                master_dimension,
                derivative_path,
                request,
                body,
            )
            .await
        }
        CacheMode::ReadOnly => match body {
            ResponseBody::Headers => Ok(Vec::new()),
            ResponseBody::Bytes => {
                render_in_memory(state, master_qoi, master_dimension, request).await
            }
        },
    }
}

/// The `200 OK` answer for one derivative request.
///
/// `GET` and `HEAD` answer the same headers. A `HEAD` caller passes an empty
/// body, so the client learns the `ETag` and the format without the bytes.
fn derivative_response(
    request: ImageRequest,
    etag: HeaderValue,
    body: Vec<u8>,
) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(request.wire_format.mime_type()),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ),
            (header::ETAG, etag),
            (
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            ),
        ],
        body,
    )
        .into_response()
}

/// Serves one derivative, and saves it on disk when the request asks for that.
///
/// `?cache=true` makes the daemon write the derivative, so the next request for
/// the same size and format is served straight from disk. `HEAD` with
/// `?cache=true` warms that file without sending image bytes, and `HEAD`
/// without it is a cheap existence and `ETag` probe.
pub(crate) async fn image(
    method: Method,
    Path(target): Path<String>,
    Query(query): Query<ImageQuery>,
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    let (address, format) = match parse_target_request(&target) {
        Ok(res) => res,
        Err((status, msg)) => return error_response(status, msg),
    };

    // A bad parameter must fail before any render work starts.
    let request = match validate_image_request(
        format,
        query.size,
        query.filter.as_deref(),
        query.quality,
        CacheMode::from_flag(query.cache),
    ) {
        Ok(request) => request,
        Err((status, msg)) => return error_response(status, msg),
    };

    let cache_root = state.config_snapshot().await.state.cache_root.clone();

    let master_qoi = match ensure_master_image(&state, &cache_root, address).await {
        Ok(path) => path,
        Err((status, msg)) => return error_response(status, msg),
    };

    let master_dimension = match master_dimension(master_qoi.clone()).await {
        Ok(dimension) => dimension,
        Err((status, msg)) => return error_response(status, msg),
    };

    let (cache_filename, derivative_path) =
        derivative_location(&cache_root, address, master_dimension, request);
    let Ok(etag) = HeaderValue::from_str(&format!("\"{cache_filename}\"")) else {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Invalid derivative file name",
        );
    };

    if headers.get(header::IF_NONE_MATCH) == Some(&etag) {
        return StatusCode::NOT_MODIFIED.into_response();
    }

    let bytes = match serve_derivative(
        &state,
        master_qoi,
        master_dimension,
        derivative_path,
        request,
        ResponseBody::from_method(&method),
    )
    .await
    {
        Ok(bytes) => bytes,
        Err((status, msg)) => return error_response(status, msg),
    };

    derivative_response(request, etag, bytes)
}
