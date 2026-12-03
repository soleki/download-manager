//! Tiny CLI for the engine:
//!
//! ```text
//! cargo run -p dm-engine --example dl -- <url> [output_dir] [connections]
//! ```
//!
//! Ctrl-C kills the process; because progress is checkpointed every ~2s, simply
//! running the same command again resumes the download.

use dm_engine::{DownloadOptions, DownloadOutcome, Downloader};
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> dm_engine::Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(url) = args.next() else {
        eprintln!("usage: dl <url> [output_dir] [connections]");
        std::process::exit(2);
    };
    let output_dir = args.next().unwrap_or_else(|| ".".to_string());
    let connections = args.next().and_then(|v| v.parse().ok()).unwrap_or(8);

    let (tx, mut rx) = mpsc::unbounded_channel::<dm_engine::Progress>();
    let printer = tokio::spawn(async move {
        while let Some(p) = rx.recv().await {
            let total = p.total.map(human).unwrap_or_else(|| "?".to_string());
            let eta = p
                .eta_secs
                .map(|s| format!("{s:.0}s"))
                .unwrap_or_else(|| "-".to_string());
            println!(
                "\r{:>10} / {:<10} {:>8}/s  eta {:>5}",
                human(p.downloaded),
                total,
                human(p.speed_bps as u64),
                eta
            );
        }
    });

    let engine = Downloader::new()?;
    let outcome = engine
        .download(
            &url,
            DownloadOptions {
                output_dir: output_dir.into(),
                connections,
                ..Default::default()
            },
            None,
            Some(tx),
        )
        .await?;

    let _ = printer.await;

    match outcome {
        DownloadOutcome::Completed { path, bytes, .. } => {
            println!("\ndone: {path:?} ({})", human(bytes));
        }
        DownloadOutcome::Paused { path, downloaded } => {
            println!("\npaused: {path:?} at {}", human(downloaded));
        }
    }
    Ok(())
}

fn human(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
