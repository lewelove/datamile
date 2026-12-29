mod metrics;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use image::DynamicImage;
use serde::Serialize;

#[derive(Parser)]
#[command(
    author,
    version,
    about = "Calculate cover image entropy and chroma metrics"
)]
struct Args {
    /// Image file to measure.
    image: PathBuf,
}

#[derive(Serialize)]
struct CoverMetrics {
    chroma: f64,
    entropy: usize,
}

fn calculate_metrics(image: &DynamicImage) -> Result<CoverMetrics> {
    Ok(CoverMetrics {
        chroma: metrics::calculate_chroma(image),
        entropy: metrics::calculate_entropy(image)?,
    })
}

fn main() -> Result<()> {
    let args = Args::parse();
    let image = image::open(&args.image)
        .with_context(|| format!("Failed to open image at {}", args.image.display()))?;
    let result = calculate_metrics(&image)?;

    println!("{}", serde_json::to_string(&result)?);

    Ok(())
}
