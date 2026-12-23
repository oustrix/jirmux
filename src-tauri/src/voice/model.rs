//! Whisper's model: whether it is here, and its download.

use crate::config::lock;
use crate::http::error_chain;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use ts_rs::TS;

pub const NAME: &str = "ggml-large-v3-q5_0.bin";
pub const URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-q5_0.bin";
pub const SHA256: &str = "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1";

/// Progress is told once per so many bytes.
const TELL_EVERY: u64 = 4 << 20;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[ts(export)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VoiceModel {
    Missing,
    Downloading {
        #[ts(type = "number")]
        done: u64,
        /// 0: not known yet.
        #[ts(type = "number")]
        total: u64,
    },
    Ready,
}

#[derive(Default)]
struct Current {
    /// Of the download that counts: one that was cancelled finds another.
    number: u64,
    /// Done and total, while one runs.
    progress: Option<(u64, u64)>,
}

pub struct Model {
    file: PathBuf,
    url: String,
    sha256: String,
    current: Mutex<Current>,
}

/// Deletes the unfinished file of a download that did not succeed.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Model {
    pub fn new(dir: &Path, url: &str, sha256: &str) -> Self {
        Model {
            file: dir.join(NAME),
            url: url.into(),
            sha256: sha256.into(),
            current: Mutex::default(),
        }
    }

    /// The model's file, once it is whole.
    pub fn file(&self) -> Option<&Path> {
        self.file.is_file().then_some(&self.file)
    }

    pub fn status(&self) -> VoiceModel {
        match lock(&self.current).progress {
            Some((done, total)) => VoiceModel::Downloading { done, total },
            None if self.file().is_some() => VoiceModel::Ready,
            None => VoiceModel::Missing,
        }
    }

    pub fn cancel(&self) {
        let mut current = lock(&self.current);
        current.number += 1;
        current.progress = None;
    }

    /// Downloads the model unless it is here or on its way. `changed` is
    /// called whenever `status` tells something new. A cancelled download is
    /// not an error.
    pub async fn download(&self, changed: impl Fn()) -> Result<(), String> {
        let number = {
            let mut current = lock(&self.current);
            if current.progress.is_some() || self.file().is_some() {
                return Ok(());
            }
            current.number += 1;
            current.progress = Some((0, 0));
            current.number
        };
        changed();
        let result = self.fetch(number, &changed).await;
        {
            let mut current = lock(&self.current);
            if current.number != number {
                return Ok(());
            }
            current.progress = None;
        }
        changed();
        result
    }

    /// False once the download was cancelled.
    fn tell(&self, number: u64, done: u64, total: u64) -> bool {
        let mut current = lock(&self.current);
        let counts = current.number == number;
        if counts {
            current.progress = Some((done, total));
        }
        counts
    }

    async fn fetch(&self, number: u64, changed: &impl Fn()) -> Result<(), String> {
        let failed =
            |e: reqwest::Error| format!("The model could not be downloaded: {}", error_chain(&e));
        let disk = |e: std::io::Error| format!("The model could not be saved: {e}");
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(30));
        #[cfg(test)]
        let http = http.no_proxy();
        // Redirects to the storage of Hugging Face are followed: nothing
        // secret is sent, and the content is checked.
        let mut answer = http
            .build()
            .and_then(|c| c.get(&self.url).build().map(|r| (c, r)))
            .map(|(c, r)| c.execute(r))
            .map_err(failed)?
            .await
            .and_then(|a| a.error_for_status())
            .map_err(failed)?;
        let total = answer.content_length().unwrap_or(0);

        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(disk)?;
        }
        let part = Part(self.file.with_extension(format!("{number}.part")));
        let mut file = std::fs::File::create(&part.0).map_err(disk)?;
        let mut hash = Sha256::new();
        let (mut done, mut told) = (0, 0);
        while let Some(bytes) = answer.chunk().await.map_err(failed)? {
            file.write_all(&bytes).map_err(disk)?;
            hash.update(&bytes);
            done += bytes.len() as u64;
            if !self.tell(number, done, total) {
                return Ok(());
            }
            if done - told >= TELL_EVERY {
                told = done;
                changed();
            }
        }
        file.sync_all().map_err(disk)?;
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != self.sha256 {
            return Err("The downloaded model is damaged. Try again.".into());
        }
        let current = lock(&self.current);
        if current.number == number {
            std::fs::rename(&part.0, &self.file).map_err(disk)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// SHA-256 of "model".
    const GOOD: &str = "9372c470eeadd5ecd9c3c74c2b3cb633f8e2f2fad799250a0f70d652b6b825e4";

    async fn server(answer: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(answer)
            .mount(&server)
            .await;
        server
    }

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
    }

    #[tokio::test]
    async fn downloads_once() {
        let server = server(ResponseTemplate::new(200).set_body_string("model")).await;
        let dir = tempfile::tempdir().unwrap();
        let model = Model::new(dir.path(), &server.uri(), GOOD);
        assert_eq!(model.status(), VoiceModel::Missing);
        let seen = Mutex::new(Vec::new());
        model
            .download(|| lock(&seen).push(model.status()))
            .await
            .unwrap();
        assert_eq!(
            *lock(&seen),
            [
                VoiceModel::Downloading { done: 0, total: 0 },
                VoiceModel::Ready
            ]
        );
        assert_eq!(std::fs::read(model.file().unwrap()).unwrap(), b"model");
        model.download(|| ()).await.unwrap();
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert_eq!(files(dir.path()), 1);
    }

    #[tokio::test]
    async fn a_failure_leaves_nothing_and_can_be_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        for answer in [
            ResponseTemplate::new(200).set_body_string("another"),
            ResponseTemplate::new(404),
        ] {
            let server = server(answer).await;
            let model = Model::new(dir.path(), &server.uri(), GOOD);
            for _ in 0..2 {
                assert!(model.download(|| ()).await.is_err());
                assert_eq!(model.status(), VoiceModel::Missing);
                assert_eq!(files(dir.path()), 0);
            }
        }
    }

    #[tokio::test]
    async fn cancelled_is_missing_at_once_and_stays_so() {
        let slow = ResponseTemplate::new(200)
            .set_body_string("model")
            .set_delay(Duration::from_millis(200));
        let server = server(slow).await;
        let dir = tempfile::tempdir().unwrap();
        let model = Arc::new(Model::new(dir.path(), &server.uri(), GOOD));
        let running = tokio::spawn({
            let model = model.clone();
            async move { model.download(|| ()).await }
        });
        while model.status() == VoiceModel::Missing {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        model.cancel();
        assert_eq!(model.status(), VoiceModel::Missing);
        running.await.unwrap().unwrap();
        assert_eq!(model.status(), VoiceModel::Missing);
        assert_eq!(files(dir.path()), 0);
    }
}
