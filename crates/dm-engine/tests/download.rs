use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Response, StatusCode};
use axum::routing::get;
use axum::Router;
use bytes::Bytes;
use dm_engine::{DownloadOptions, DownloadOutcome, Downloader};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

fn payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 31 + 7) % 251) as u8).collect()
}

/// Minimal HTTP file server that honours `Range` requests and streams each
/// 16 KiB chunk with a small delay, so pause/resume can be exercised.
async fn file_handler(State(data): State<Arc<Vec<u8>>>, headers: HeaderMap) -> Response<Body> {
    let total = data.len() as u64;
    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());

    let (status, start, end) = match range_header {
        Some(raw) => {
            let spec = raw.trim().trim_start_matches("bytes=");
            let (s, e) = spec.split_once('-').unwrap_or(("0", ""));
            let start: u64 = s.trim().parse().unwrap_or(0);
            let end: u64 = if e.trim().is_empty() {
                total - 1
            } else {
                e.trim().parse::<u64>().unwrap_or(total - 1)
            }
            .min(total - 1);
            (StatusCode::PARTIAL_CONTENT, start, end)
        }
        None => (StatusCode::OK, 0, total - 1),
    };

    if start > end || start >= total {
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
        resp.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes */{total}")).unwrap(),
        );
        return resp;
    }

    let slice = data[start as usize..=end as usize].to_vec();
    let len = slice.len();

    let body = if range_header.is_some() {
        let chunks: Vec<Bytes> = slice
            .chunks(16 * 1024)
            .map(Bytes::copy_from_slice)
            .collect();
        let stream = futures_util::stream::iter(chunks).then(|chunk| async move {
            tokio::time::sleep(Duration::from_millis(4)).await;
            Ok::<Bytes, std::io::Error>(chunk)
        });
        Body::from_stream(stream)
    } else {
        Body::from(slice)
    };

    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp.headers_mut().insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap(),
    );
    if status == StatusCode::PARTIAL_CONTENT {
        resp.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")).unwrap(),
        );
    }
    resp
}

async fn spawn_server(data: Vec<u8>) -> String {
    let app = Router::new()
        .route("/file", get(file_handler))
        .with_state(Arc::new(data));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}/file")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_in_segments_and_verifies_checksum() {
    let data = payload(4 * 1024 * 1024);
    let expected = hex::encode(Sha256::digest(&data));
    let url = spawn_server(data.clone()).await;

    let dir = tempfile::tempdir().unwrap();
    let engine = Downloader::new().unwrap();

    let outcome = engine
        .download(
            &url,
            DownloadOptions {
                output_dir: dir.path().to_path_buf(),
                connections: 4,
                sha256: Some(expected.clone()),
                ..Default::default()
            },
            None,
            None,
        )
        .await
        .unwrap();

    let DownloadOutcome::Completed {
        path,
        bytes,
        sha256,
    } = outcome
    else {
        panic!("expected completion, got {outcome:?}");
    };

    assert_eq!(bytes, data.len() as u64);
    assert_eq!(sha256.as_deref(), Some(expected.as_str()));
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(!dm_engine::util::state_path(&path).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pauses_then_resumes_to_a_valid_file() {
    let data = payload(8 * 1024 * 1024);
    let expected = hex::encode(Sha256::digest(&data));
    let url = spawn_server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();

    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let url2 = url.clone();
    let out_dir = dir.path().to_path_buf();

    let handle = tokio::spawn(async move {
        let engine = Downloader::new().unwrap();
        engine
            .download(
                &url2,
                DownloadOptions {
                    output_dir: out_dir,
                    connections: 4,
                    ..Default::default()
                },
                Some(c2),
                None,
            )
            .await
    });

    // Let some bytes flow, then pause.
    tokio::time::sleep(Duration::from_millis(150)).await;
    cancel.cancel();

    let outcome = handle.await.unwrap().unwrap();
    let DownloadOutcome::Paused { downloaded, .. } = outcome else {
        panic!("expected pause, got {outcome:?}");
    };
    assert!(downloaded > 0, "download should have made progress");
    assert!(downloaded < data.len() as u64, "download should be partial");

    // Resume and verify the reassembled file.
    let engine = Downloader::new().unwrap();
    let outcome = engine
        .download(
            &url,
            DownloadOptions {
                output_dir: dir.path().to_path_buf(),
                connections: 4,
                sha256: Some(expected.clone()),
                ..Default::default()
            },
            None,
            None,
        )
        .await
        .unwrap();

    let DownloadOutcome::Completed { path, bytes, .. } = outcome else {
        panic!("expected completion, got {outcome:?}");
    };
    assert_eq!(bytes, data.len() as u64);
    assert_eq!(std::fs::read(&path).unwrap(), data);
}
