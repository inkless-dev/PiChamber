//! Session routes that `api.rs` does not cover.

use serde::Serialize;

use crate::api::session_path;
use crate::error::ClientError;
use crate::http::{CallOptions, HttpClient, Method};

impl HttpClient {
    /// `POST /api/pi/sessions/:id/archive` with `{ sessionId, archived,
    /// directory? }` (`archiveSession` in `client.ts`; 204). The directory
    /// travels in the body, not the query.
    pub fn archive_session(
        &self,
        session_id: &str,
        archived: bool,
        directory: Option<&str>,
    ) -> Result<(), ClientError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            session_id: &'a str,
            archived: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            directory: Option<&'a str>,
        }
        let body = Body {
            session_id,
            archived,
            directory: directory.filter(|d| !d.is_empty()),
        };
        self.empty(
            Method::Post,
            &session_path(session_id, "/archive"),
            &[],
            Some(&body),
            CallOptions::default(),
        )
    }
}
