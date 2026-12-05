use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use datamile_fs::write_atomic;
use datamile_images::{
    FilterType, FitMode, ImageError, ImageWireFormat, MAX_IMAGE_DIMENSION,
    derivative_filename, master_dir, master_path, parse_filter, parse_fit_mode,
    parse_wire_format, read_master_dimension, render_derivative_from_master,
    write_master_at_size, write_master_qoi,
};
use futures::stream::{self, StreamExt};
use serde::Deserialize;
use serde_json::json;

use crate::state::{ImageClaim, ServerState};

#[derive(Deserialize)]
pub(crate) struct ImageQuery {
    pub size: Option<u32>,
    pub filter: Option<String>,
    pub quality: Option<u8>,
}

#[derive(Deserialize)]
pub(crate) struct CacheImagesPayload {
    #[serde(default, deserialize_with = "deserialize_names_or_addresses")]
    pub names: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_names_or_addresses")]
    pub addresses: Option<Vec<String>>,
    pub format: String,
    pub size: u32,
    pub filter: String,
    pub quality: Option<u8>,
}

fn deserialize_names_or_addresses<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        Single(String),
        Multiple(Vec<String>),
    }

    match Option::<StringOrVec>::deserialize(deserializer)? {
        Some(StringOrVec::Single(s)) => Ok(Some(vec![s])),
        Some(StringOrVec::Multiple(v)) => Ok(Some(v)),
        None => Ok(None),
    }
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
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
    let edit = lookup.spec.edit.clone();

    let blob_path_clone = master_qoi.clone();

    // The guard travels with the blocking work: a dropped request must not
    // release the claim while the image is still being rendered.
    let gen_result = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        match edit {
            Some(edit) => write_master_at_size(
                &original_path,
                &blob_path_clone,
                parse_fit_mode(&edit.fit).unwrap_or(FitMode::Inside),
                parse_filter(&edit.filter).unwrap_or(FilterType::CatmullRom),
                edit.width,
                edit.height,
            )
            .ok()?,
            None => write_master_qoi(&original_path, &blob_path_clone, None).ok()?,
        }
        Some(())
    })
    .await;

    match gen_result {
        Ok(Some(())) => Ok(master_qoi),
        Ok(None) => Err(not_found),
        Err(_) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Image render task failed",
        )),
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
            ImageError::Io(_) => (StatusCode::NOT_FOUND, "Failed to read master image"),
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Invalid master image header",
            ),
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
}

impl ImageRequest {
    /// The requested edge size, or the master edge when the request leaves it out.
    fn resolved_size(&self, master_dimension: u32) -> u32 {
        self.size.unwrap_or(master_dimension)
    }
}

/// Checks the raw request values once for both image routes.
///
/// The format must be a known extension, `size` must be in `1..=4096`, the
/// filter must be a known name, and JPEG quality must be in `1..=100`. A
/// missing value takes the same default on both routes, so the same input
/// always passes or fails the same way.
fn validate_image_request(
    format: &str,
    size: Option<u32>,
    filter: Option<&str>,
    quality: Option<u8>,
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
    })
}

/// Cache name and full path of the derivative one request asks for.
///
/// The serve route and the prewarm route both build the path here, so a
/// prewarmed file is always the file the serve route reads back.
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

async fn render_in_memory(
    master_qoi: PathBuf,
    master_dimension: u32,
    request: ImageRequest,
) -> Result<Vec<u8>, StatusCode> {
    let size = request.resolved_size(master_dimension);

    tokio::task::spawn_blocking(move || {
        render_derivative_from_master(
            &master_qoi,
            size,
            master_dimension,
            request.filter,
            request.wire_format,
            request.quality,
        )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    .and_then(|result| result.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR))
}

pub(crate) async fn image(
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
    ) {
        Ok(request) => request,
        Err((status, msg)) => return error_response(status, msg),
    };

    let cache_root = state.config_snapshot().await.state.cache_root.clone();

    let master_qoi = match ensure_master_image(&state, &cache_root, address).await {
        Ok(path) => path,
        Err((status, msg)) => return error_response(status, msg),
    };

    let m_dimension = match master_dimension(master_qoi.clone()).await {
        Ok(dim) => dim,
        Err((status, msg)) => return error_response(status, msg),
    };

    let (cache_filename, cached_file_path) =
        derivative_location(&cache_root, address, m_dimension, request);
    let etag = format!("\"{cache_filename}\"");

    if let Some(if_none_match) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        && if_none_match == etag
    {
        return StatusCode::NOT_MODIFIED.into_response();
    }

    let bytes = if let Ok(data) = tokio::fs::read(&cached_file_path).await {
        data
    } else {
        match render_in_memory(master_qoi, m_dimension, request).await {
            Ok(data) => data,
            Err(status) => return error_response(status, "Image processing error"),
        }
    };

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
            (
                header::ETAG,
                HeaderValue::try_from(etag.as_str())
                    .unwrap_or_else(|_| HeaderValue::from_static("\"\"")),
            ),
            (
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            ),
        ],
        bytes,
    )
        .into_response()
}

/// Renders and stores one cached derivative, or gives up quietly.
///
/// One failing address must not stop the rest of the batch: the next request
/// for that address renders it again.
async fn cache_one_image(
    state: &ServerState,
    cache_root: &StdPath,
    address: &str,
    request: ImageRequest,
) {
    let Ok(master_qoi) = ensure_master_image(state, cache_root, address).await else {
        return;
    };

    let Ok(m_dimension) = master_dimension(master_qoi.clone()).await else {
        return;
    };

    let size = request.resolved_size(m_dimension);
    let (_, target_path) = derivative_location(cache_root, address, m_dimension, request);

    // An unreadable path is reported by `exists`; drop this candidate instead
    // of answering from a stale one.
    match exists(&target_path).await {
        Ok(false) => {}
        Ok(true) | Err(_) => return,
    }

    let Some(ImageClaim::Claimed(guard)) = state.images.claim(target_path.clone()) else {
        return;
    };

    // The guard travels with the blocking work: a dropped batch must not
    // release the claim while the derivative is still being rendered.
    let _ = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let encoded = render_derivative_from_master(
            &master_qoi,
            size,
            m_dimension,
            request.filter,
            request.wire_format,
            request.quality,
        )
        .ok()?;
        write_atomic(&target_path, &encoded).ok()?;
        Some(())
    })
    .await;
}

/// Prewarms the requested derivatives at a bounded concurrency.
///
/// The batch stops starting new addresses when the daemon shuts down. A render
/// that is already running finishes, because dropping the stream does not stop
/// its blocking task, and that task holds its [`ImageClaim`] until it is done.
async fn run_cache_images_batch(
    state: Arc<ServerState>,
    names: Option<Vec<String>>,
    addresses: Option<Vec<String>>,
    request: ImageRequest,
) {
    let target_addresses = state
        .image_addresses(names.as_deref(), addresses.as_deref())
        .await;

    if target_addresses.is_empty() {
        return;
    }

    let (cache_root, concurrency) = {
        let config = state.config_snapshot().await;
        let jobs = config.state.compiler_jobs().unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(4, std::num::NonZero::get)
        });
        (config.state.cache_root.clone(), jobs.max(1))
    };

    let batch_state = &state;
    let batch =
        stream::iter(target_addresses).for_each_concurrent(concurrency, |address| {
            let cache_root = cache_root.clone();

            async move {
                cache_one_image(batch_state, &cache_root, &address, request).await;
            }
        });

    tokio::select! {
        () = batch => {}
        () = state.shutdown.wait() => {
            log::info!("image prewarm stopped on shutdown");
        }
    }
}

pub(crate) async fn trigger_cache_images(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<CacheImagesPayload>,
) -> Response {
    let has_names = payload.names.as_ref().is_some_and(|n| !n.is_empty());
    let has_addrs = payload.addresses.as_ref().is_some_and(|a| !a.is_empty());

    if !has_names && !has_addrs {
        return error_response(
            StatusCode::BAD_REQUEST,
            "At least one of 'names' or 'addresses' must be provided",
        );
    }

    let request = match validate_image_request(
        &payload.format,
        Some(payload.size),
        Some(&payload.filter),
        payload.quality,
    ) {
        Ok(request) => request,
        Err((status, msg)) => return error_response(status, msg),
    };

    let state_clone = Arc::clone(&state);
    tokio::spawn(async move {
        run_cache_images_batch(state_clone, payload.names, payload.addresses, request)
            .await;
    });

    StatusCode::ACCEPTED.into_response()
}
