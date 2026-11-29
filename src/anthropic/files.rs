//! Workspace-scoped file uploads, metadata, paginated listings and downloads.
use super::AnthropicClient;
use serde::Deserialize;
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Debug, Deserialize)]
pub struct FileMetadata {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub created_at: String,
    #[serde(default)]
    pub downloadable: bool,
}

#[derive(Debug, Deserialize)]
pub struct FilePage {
    pub data: Vec<FileMetadata>,
    pub has_more: bool,
    pub last_id: Option<String>,
}

impl AnthropicClient {
    fn file_request<B>(&self, req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        self.authenticated(req)
            .header("anthropic-beta", "files-api-2025-04-14")
    }
    fn file_url(&self, id: &str) -> Result<String, String> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("invalid file id".into());
        }
        Ok(format!("{}/files/{id}", self.api_root))
    }
    pub fn upload_file(&self, path: &Path, mime: &str) -> Result<FileMetadata, String> {
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("expected a UTF-8 filename")?;
        let file = File::open(path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        self.upload_reader(filename, mime, file, Some(size))
    }
    pub fn upload_reader(
        &self,
        name: &str,
        mime: &str,
        reader: impl Read,
        size: Option<u64>,
    ) -> Result<FileMetadata, String> {
        if name.is_empty()
            || name.chars().any(char::is_control)
            || mime.is_empty()
            || !mime.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("invalid upload filename or MIME type".into());
        }
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        let boundary = format!("swarm-{:032x}", rand::random::<u128>());
        let prefix=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{escaped}\"\r\nContent-Type: {mime}\r\n\r\n");
        let suffix = format!("\r\n--{boundary}--\r\n");
        let mut req = self
            .file_request(self.http.post(format!("{}/files", self.api_root)))
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            );
        if let Some(n) = size {
            let length = n
                .checked_add((prefix.len() + suffix.len()) as u64)
                .ok_or("upload length overflow")?;
            req = req.header("Content-Length", length.to_string());
        }
        let mut body = prefix.as_bytes().chain(reader).chain(suffix.as_bytes());
        req.send(ureq::SendBody::from_reader(&mut body))
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())
    }
    pub fn file_metadata(&self, id: &str) -> Result<FileMetadata, String> {
        self.file_request(self.http.get(self.file_url(id)?))
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())
    }
    pub fn list_files(&self, after: Option<&str>) -> Result<FilePage, String> {
        let mut req = self.file_request(self.http.get(format!("{}/files", self.api_root)));
        if let Some(cursor) = after {
            req = req.query("after_id", cursor);
        }
        req.call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())
    }
    pub fn download_file(&self, id: &str, destination: &mut impl Write) -> Result<u64, String> {
        let response = self
            .file_request(self.http.get(format!("{}/content", self.file_url(id)?)))
            .call()
            .map_err(|e| e.to_string())?;
        io::copy(&mut response.into_body().into_reader(), destination).map_err(|e| e.to_string())
    }
    pub fn delete_file(&self, id: &str) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Deleted {
            id: String,
            #[serde(rename = "type")]
            kind: String,
        }
        let result: Deleted = self
            .file_request(self.http.delete(self.file_url(id)?))
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())?;
        if result.id != id || result.kind != "file_deleted" {
            return Err("unexpected file deletion receipt".into());
        }
        Ok(())
    }
}
