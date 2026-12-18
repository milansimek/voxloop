use crate::config::ModelTarget;
use futures_util::StreamExt;
use std::path::{Path, PathBuf};
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tracing::info;

#[derive(Debug, Error)]
pub enum DownloadError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected HTTP status {status} downloading {url}")]
    HttpStatus { status: u16, url: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

struct ModelArtifact {
    subdir: &'static str,
    filename: &'static str,
    url: &'static str,
}

const KOKORO_ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        subdir: "kokoro",
        filename: "model_q8.onnx",
        url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/main/onnx/model_quantized.onnx",
    },
    ModelArtifact {
        subdir: "kokoro",
        filename: "voices-v1.0.bin",
        url: "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin",
    },
];

const PARAKEET_ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        subdir: "parakeet-v3",
        filename: "nemo128.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/nemo128.onnx",
    },
    ModelArtifact {
        subdir: "parakeet-v3",
        filename: "encoder-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/encoder-model.int8.onnx",
    },
    ModelArtifact {
        subdir: "parakeet-v3",
        filename: "decoder_joint-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/decoder_joint-model.int8.onnx",
    },
    ModelArtifact {
        subdir: "parakeet-v3",
        filename: "vocab.txt",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/vocab.txt",
    },
];

pub const SPEAKER_MODEL_FILENAME: &str = "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx";

const SPEAKER_ARTIFACTS: &[ModelArtifact] = &[ModelArtifact {
    subdir: "speaker",
    filename: SPEAKER_MODEL_FILENAME,
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx",
}];

pub fn speaker_model_path(data_dir: &Path) -> PathBuf {
    data_dir
        .join("models")
        .join("speaker")
        .join(SPEAKER_MODEL_FILENAME)
}

pub async fn ensure_speaker_model(data_dir: &Path) -> Result<PathBuf, String> {
    let artifact = &SPEAKER_ARTIFACTS[0];
    let dir = data_dir.join("models").join(artifact.subdir);
    let dest = dir.join(artifact.filename);

    if let Ok(meta) = tokio::fs::metadata(&dest).await
        && meta.len() > 0
    {
        return Ok(dest);
    }

    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("failed creating speaker model dir {}: {e}", dir.display()))?;

    let client = reqwest::Client::builder()
        .user_agent(concat!("voxloop-server/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("failed creating HTTP client: {e}"))?;

    download_file(&client, artifact.url, &dest)
        .await
        .map_err(|e| format!("failed downloading speaker verification model: {e}"))?;

    Ok(dest)
}

pub async fn download_models(
    data_dir: &Path,
    target: ModelTarget,
) -> Result<(), DownloadError> {
    let models_root = data_dir.join("models");
    let client = reqwest::Client::builder()
        .user_agent(concat!("voxloop-server/", env!("CARGO_PKG_VERSION")))
        .build()?;

    let mut list: Vec<&ModelArtifact> = Vec::new();
    match target {
        ModelTarget::All => {
            list.extend(KOKORO_ARTIFACTS.iter());
            list.extend(PARAKEET_ARTIFACTS.iter());
            list.extend(SPEAKER_ARTIFACTS.iter());
        }
        ModelTarget::Kokoro => {
            list.extend(KOKORO_ARTIFACTS.iter());
        }
        ModelTarget::Parakeet => {
            list.extend(PARAKEET_ARTIFACTS.iter());
        }
        ModelTarget::Speaker => {
            list.extend(SPEAKER_ARTIFACTS.iter());
        }
    }

    for item in list {
        let dir = models_root.join(item.subdir);
        tokio::fs::create_dir_all(&dir).await?;
        let dest = dir.join(item.filename);

        if let Ok(meta) = tokio::fs::metadata(&dest).await
            && meta.len() > 0
        {
            info!(
                file = %dest.display(),
                bytes = meta.len(),
                "model file already present; skipping"
            );
            continue;
        }

        download_file(&client, item.url, &dest).await?;
    }

    info!(dir = %models_root.display(), "model download complete");
    Ok(())
}

async fn download_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
) -> Result<(), DownloadError> {
    info!(url, dest = %dest.display(), "downloading model file");
    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(DownloadError::HttpStatus {
            status: resp.status().as_u16(),
            url: url.to_string(),
        });
    }

    let total = resp.content_length();
    let part_path = dest.with_extension("part");
    let mut file = tokio::fs::File::create(&part_path).await?;
    let mut stream = resp.bytes_stream();

    let mut downloaded: u64 = 0;
    let mut next_log_at: u64 = 10 * 1024 * 1024;
    let mut last_pct_logged: u64 = 0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        file.write_all(&chunk).await?;
        downloaded += chunk.len() as u64;

        if let Some(total_bytes) = total
            && total_bytes > 0
        {
            let pct = (downloaded * 100) / total_bytes;
            if pct >= last_pct_logged + 20 && pct < 100 {
                last_pct_logged = pct;
                info!(
                    file = %dest.file_name().unwrap_or_default().to_string_lossy(),
                    percent = pct,
                    mb = downloaded / (1024 * 1024),
                    total_mb = total_bytes / (1024 * 1024),
                    "download progress"
                );
            }
        } else if downloaded >= next_log_at {
            next_log_at += 10 * 1024 * 1024;
            info!(
                file = %dest.file_name().unwrap_or_default().to_string_lossy(),
                mb = downloaded / (1024 * 1024),
                "download progress"
            );
        }
    }

    file.flush().await?;
    drop(file);
    tokio::fs::rename(&part_path, dest).await?;
    info!(
        file = %dest.display(),
        bytes = downloaded,
        "saved model file"
    );
    Ok(())
}
