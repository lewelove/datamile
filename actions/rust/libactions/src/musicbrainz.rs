use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::{Client, StatusCode};
use serde_json::Value;

const RATE_LIMIT_DELAY: Duration = Duration::from_millis(1050);
const RETRY_DELAY: Duration = Duration::from_millis(1500);
const USER_AGENT: &str = "Datamile/0.1.0 https://github.com/lewelove/datamile";
const BROWSE_LIMIT: usize = 100;
const DEFAULT_BASE_URL: &str = "https://musicbrainz.org";

/// One `MusicBrainz` page URL target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicBrainzTarget {
    Release(String),
    ReleaseGroup(String),
}

#[must_use]
pub fn parse_musicbrainz_url(url: &str) -> Option<MusicBrainzTarget> {
    let trimmed = url.trim();
    if let Some(id_str) = trimmed.split("musicbrainz.org/release-group/").nth(1) {
        return extract_mbid(id_str).map(MusicBrainzTarget::ReleaseGroup);
    }
    if let Some(id_str) = trimmed.split("musicbrainz.org/release/").nth(1) {
        return extract_mbid(id_str).map(MusicBrainzTarget::Release);
    }
    None
}

#[must_use]
pub fn extract_mbid(raw: &str) -> Option<String> {
    let clean = raw
        .split('/')
        .next()
        .unwrap_or(raw)
        .split('?')
        .next()
        .unwrap_or(raw)
        .split('#')
        .next()
        .unwrap_or(raw)
        .trim();

    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

/// The `MusicBrainz` API client shared by the action programs.
pub struct MusicBrainzClient {
    http_client: Client,
    base_url: String,
}

impl MusicBrainzClient {
    pub fn new() -> Result<Self> {
        Self::at(DEFAULT_BASE_URL)
    }

    fn at(base_url: impl Into<String>) -> Result<Self> {
        let http_client = Client::builder()
            .user_agent(USER_AGENT)
            .build()
            .context("Failed to build HTTP client")?;

        Ok(Self {
            http_client,
            base_url: base_url.into(),
        })
    }

    pub async fn fetch_release(
        &self,
        release_id: &str,
        retry_count: usize,
    ) -> Result<Value> {
        let url = format!(
            "{}/ws/2/release/{release_id}?inc=recordings+artist-credits+labels+discids+isrcs+media+release-groups+genres+tags+ratings+aliases+annotation+url-rels&fmt=json",
            self.base_url
        );

        self.fetch_with_retry(&url, retry_count).await
    }

    pub async fn fetch_release_group(
        &self,
        rg_id: &str,
        retry_count: usize,
    ) -> Result<Value> {
        let url = format!(
            "{}/ws/2/release-group/{rg_id}?inc=artists+ratings+genres+tags+aliases+annotation+url-rels&fmt=json",
            self.base_url
        );

        self.fetch_with_retry(&url, retry_count).await
    }

    pub async fn browse_all_releases(
        &self,
        rg_id: &str,
        retry_count: usize,
    ) -> Result<Value> {
        let mut all_releases = Vec::new();
        let mut offset = 0;

        loop {
            let url = format!(
                "{}/ws/2/release?release-group={rg_id}&inc=media+recordings+artist-credits+labels+discids+isrcs+release-groups+genres+tags+ratings+aliases&limit={BROWSE_LIMIT}&offset={offset}&fmt=json",
                self.base_url
            );

            let page_val = self.fetch_with_retry(&url, retry_count).await?;
            let total_count = page_val
                .get("release-count")
                .and_then(Value::as_u64)
                .and_then(|count| usize::try_from(count).ok())
                .unwrap_or(0);

            let Some(releases) = page_val.get("releases").and_then(Value::as_array)
            else {
                break;
            };

            if releases.is_empty() {
                break;
            }

            let page_len = releases.len();
            all_releases.extend(releases.clone());
            offset += page_len;

            if offset >= total_count {
                break;
            }

            tokio::time::sleep(RATE_LIMIT_DELAY).await;
        }

        Ok(Value::Array(all_releases))
    }

    async fn fetch_with_retry(&self, url: &str, retry_count: usize) -> Result<Value> {
        let mut attempts = 0;

        loop {
            match self.http_client.get(url).send().await {
                Ok(response) => {
                    let status = response.status();

                    if status.is_success() {
                        return response
                            .json()
                            .await
                            .context("Failed to parse JSON response");
                    }

                    let retryable = status.is_server_error()
                        || status == StatusCode::TOO_MANY_REQUESTS;

                    if attempts < retry_count && retryable {
                        attempts += 1;
                        tokio::time::sleep(RETRY_DELAY).await;
                        continue;
                    }

                    anyhow::bail!(
                        "MusicBrainz request to {url} returned status {status}"
                    );
                }
                Err(error) => {
                    if attempts < retry_count {
                        attempts += 1;
                        tokio::time::sleep(RETRY_DELAY).await;
                        continue;
                    }

                    return Err(error).context(format!("Failed request to {url}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
