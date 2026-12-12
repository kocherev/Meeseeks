//! Measure a paired device while its app is closed. Never submit the outbox or print messages.
use anyhow::{Context, Result, ensure};
use meeseeks_device::Device;
use std::{path::Path, time::Instant};

const TRIALS: usize = 100;

async fn measure(label: &str, mut trial: impl AsyncFnMut() -> Result<()>) -> Result<()> {
    let mut samples = Vec::with_capacity(TRIALS);
    for _ in 0..TRIALS {
        let start = Instant::now();
        if trial().await.is_ok() {
            samples.push(start.elapsed().as_micros());
        }
    }
    samples.sort_unstable();
    let n = samples.len();
    println!("{label}: {n}/{TRIALS} reads, {} failures", TRIALS - n);
    if n > 0 {
        let p = |v: usize| samples[(n * v).div_ceil(100) - 1];
        println!(
            "microseconds: min {} p50 {} p95 {} max {}",
            samples[0],
            p(50),
            p(95),
            samples[n - 1]
        );
    }
    ensure!(n == TRIALS, "At least one read failed.");
    Ok(())
}

async fn read(device: &Device) -> Result<()> {
    let after = device.cursor().await?;
    let page = device.pull(after, false, None).await?;
    ensure!(
        page.changes.is_empty() && page.live.is_none() && !page.more,
        "The conversation changed. Run again when idle."
    );
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .context("Pass the paired device directory.")?;
    let dir = Path::new(&path);
    let device = Device::open(dir).await?;
    read(&device).await?;
    measure("Reused client", async || read(&device).await).await?;
    drop(device);
    measure("Fresh client including cache open", async || {
        let device = Device::open(dir).await?;
        read(&device).await
    })
    .await
}
