use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter};

use crate::downloads::DownloadState;
use crate::errors::ErrorCode;
use crate::protocol::ConnectionStatus;
use crate::updater::UpdaterState;

pub const PROMPT_EVENT: &str = "prompt:event";
pub const CONNECTION_STATUS_CHANGED: &str = "connection:status-changed";
pub const HISTORY_CHANGED: &str = "history:changed";
pub const DOWNLOAD_STATE: &str = "download:state";
pub const UPDATER_STATE: &str = "updater:state";
pub const NOTICE: &str = "app:notice";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PromptEvent {
    Start {
        request_id: String,
        session_id: String,
    },
    Delta {
        request_id: String,
        content: String,
    },
    Tool {
        request_id: String,
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        name: String,
        arguments: Value,
        truncated: bool,
        line_index: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        content_offset: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        display: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ui_request_id: Option<String>,
    },
    #[serde(rename = "tool_wait")]
    ToolWait {
        request_id: String,
        session_id: String,
        ui_request_id: String,
        tool_call_id: String,
        response_type: String,
    },
    #[serde(rename = "tool_result")]
    ToolResult {
        request_id: String,
        session_id: String,
        ui_request_id: String,
        tool_call_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
    },
    #[serde(rename = "file_ref")]
    FileRef {
        request_id: String,
        session_id: String,
        id: String,
        tool_call_id: String,
        name: String,
        mime: String,
        size: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        preview: Option<String>,
    },
    Done {
        request_id: String,
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        metadata: Option<Value>,
    },
    Cancelled {
        request_id: String,
        session_id: String,
    },
    Error {
        request_id: String,
        session_id: String,
        code: ErrorCode,
        message: String,
    },
}

pub trait EventSink: Send + Sync {
    fn prompt_event(&self, event: PromptEvent);
    fn connection_status(&self, status: ConnectionStatus);
    fn history_changed(&self);
    fn download_state(&self, state: &DownloadState);
    fn updater_state(&self, state: &UpdaterState);
    fn notice(&self, notice: &crate::protocol::AppNotice);
}

pub struct TauriEventSink {
    app: AppHandle,
}

impl TauriEventSink {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl EventSink for TauriEventSink {
    fn prompt_event(&self, event: PromptEvent) {
        let _ = self.app.emit(PROMPT_EVENT, event);
    }

    fn connection_status(&self, status: ConnectionStatus) {
        let _ = self.app.emit(CONNECTION_STATUS_CHANGED, status);
    }

    fn history_changed(&self) {
        let _ = self.app.emit(HISTORY_CHANGED, ());
    }

    fn download_state(&self, state: &DownloadState) {
        let _ = self.app.emit(DOWNLOAD_STATE, state);
    }

    fn updater_state(&self, state: &UpdaterState) {
        let _ = self.app.emit(UPDATER_STATE, state);
    }

    fn notice(&self, notice: &crate::protocol::AppNotice) {
        let _ = self.app.emit(NOTICE, notice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_prompt_events_with_renderer_field_names() {
        assert_eq!(
            serde_json::to_value(PromptEvent::Start {
                request_id: "request-1".to_owned(),
                session_id: "session-1".to_owned(),
            })
            .expect("start"),
            json!({
                "type": "start",
                "requestId": "request-1",
                "sessionId": "session-1"
            })
        );
        assert_eq!(
            serde_json::to_value(PromptEvent::Delta {
                request_id: "request-1".to_owned(),
                content: "hello".to_owned(),
            })
            .expect("delta"),
            json!({
                "type": "delta",
                "requestId": "request-1",
                "content": "hello"
            })
        );
        assert_eq!(
            serde_json::to_value(PromptEvent::Done {
                request_id: "request-1".to_owned(),
                session_id: "session-1".to_owned(),
                metadata: Some(json!({ "schema": 1 })),
            })
            .expect("done"),
            json!({
                "type": "done",
                "requestId": "request-1",
                "sessionId": "session-1",
                "metadata": { "schema": 1 }
            })
        );
        assert_eq!(
            serde_json::to_value(PromptEvent::Error {
                request_id: "request-1".to_owned(),
                session_id: "session-1".to_owned(),
                code: ErrorCode::Timeout,
                message: "timed out".to_owned(),
            })
            .expect("error"),
            json!({
                "type": "error",
                "requestId": "request-1",
                "sessionId": "session-1",
                "code": "timeout",
                "message": "timed out"
            })
        );
    }

    #[test]
    fn serializes_tool_and_file_events_for_the_renderer() {
        assert_eq!(
            serde_json::to_value(PromptEvent::Tool {
                request_id: "r1".to_owned(),
                session_id: "s1".to_owned(),
                id: Some("c1".to_owned()),
                name: "search".to_owned(),
                arguments: json!({ "q": "x" }),
                truncated: false,
                line_index: 2,
                content_offset: None,
                mode: Some("present".to_owned()),
                title: Some("Search".to_owned()),
                display: None,
                ui_request_id: Some("ui-1".to_owned()),
            })
            .expect("tool"),
            json!({
                "type": "tool",
                "requestId": "r1",
                "sessionId": "s1",
                "id": "c1",
                "name": "search",
                "arguments": { "q": "x" },
                "truncated": false,
                "lineIndex": 2,
                "mode": "present",
                "title": "Search",
                "uiRequestId": "ui-1"
            })
        );
        assert_eq!(
            serde_json::to_value(PromptEvent::FileRef {
                request_id: "r1".to_owned(),
                session_id: "s1".to_owned(),
                id: "f1".to_owned(),
                tool_call_id: String::new(),
                name: "a.txt".to_owned(),
                mime: "text/plain".to_owned(),
                size: 3,
                preview: Some("/9j/AA==".to_owned()),
            })
            .expect("file"),
            json!({
                "type": "file_ref",
                "requestId": "r1",
                "sessionId": "s1",
                "id": "f1",
                "toolCallId": "",
                "name": "a.txt",
                "mime": "text/plain",
                "size": 3,
                "preview": "/9j/AA=="
            })
        );
        let without_preview = serde_json::to_value(PromptEvent::FileRef {
            request_id: "r2".to_owned(),
            session_id: "s2".to_owned(),
            id: "f2".to_owned(),
            tool_call_id: String::new(),
            name: "b.txt".to_owned(),
            mime: "text/plain".to_owned(),
            size: 4,
            preview: None,
        })
        .expect("file without preview");
        assert!(without_preview.get("preview").is_none());
    }

    #[test]
    fn uses_the_documented_event_channels() {
        assert_eq!(PROMPT_EVENT, "prompt:event");
        assert_eq!(CONNECTION_STATUS_CHANGED, "connection:status-changed");
        assert_eq!(HISTORY_CHANGED, "history:changed");
        assert_eq!(DOWNLOAD_STATE, "download:state");
        assert_eq!(UPDATER_STATE, "updater:state");
        assert_eq!(NOTICE, "app:notice");
    }
}
