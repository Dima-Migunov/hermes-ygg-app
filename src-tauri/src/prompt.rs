use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use uuid::Uuid;

use crate::attachments::DecodedAttachment;
use crate::client::{
    run_exchange, run_exchange_full, ui_response_channel, PendingAttachment, UiResponse,
    UiResponseSender,
};
use crate::downloads::DownloadManager;
use crate::errors::{AppError, ErrorCode};
use crate::events::{EventSink, PromptEvent};
use crate::identity::Identity;
use crate::protocol::{is_valid_session_id, ServerFrame, ToolCall, PROMPT_TEXT_LIMIT};
use crate::sessions::{SessionStore, StoredAttachment, StoredFileRef};
use crate::sidecar::manager::SidecarManager;

const MAX_PENDING_TOOLS: usize = 64;

/// Holds progress tool frames until the text line each one describes arrives.
///
/// The server sends a tool frame before the delta that renders its summary line,
/// so the line number only exists once the delta is inspected.
struct ToolLineMatcher {
    pending: Vec<ToolCall>,
    line_count: usize,
    at_line_start: bool,
}

impl ToolLineMatcher {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
            line_count: 0,
            at_line_start: true,
        }
    }

    fn push(&mut self, call: ToolCall) {
        if self.pending.len() >= MAX_PENDING_TOOLS {
            self.pending.clear();
            return;
        }
        self.pending.push(call);
    }

    /// Matches pending tools to the non-empty lines of one delta, in stream order.
    fn match_lines(&mut self, content: &str) -> Vec<(ToolCall, usize)> {
        let segments: Vec<&str> = content.split('\n').collect();
        let base = self.line_count;
        let mut candidates = Vec::new();
        for (position, segment) in segments.iter().enumerate() {
            if (position > 0 || self.at_line_start) && !segment.trim().is_empty() {
                candidates.push(base + position);
            }
        }
        let matched = self.pending.len().min(candidates.len());
        let tools: Vec<ToolCall> = self.pending.drain(..matched).collect();
        self.line_count += segments.len() - 1;
        self.at_line_start = content.is_empty() || content.ends_with('\n');
        tools.into_iter().zip(candidates).collect()
    }

    fn clear(&mut self) {
        self.pending.clear();
    }
}

pub struct PromptCoordinator {
    identity: Identity,
    sidecar: Arc<SidecarManager>,
    sessions: SessionStore,
    downloads: Arc<DownloadManager>,
    events: Arc<dyn EventSink>,
    busy: AtomicBool,
    in_flight: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    active_turn: Mutex<Option<(String, String)>>,
    ui_control: Mutex<Option<UiResponseSender>>,
}

impl PromptCoordinator {
    pub fn new(
        identity: Identity,
        sidecar: Arc<SidecarManager>,
        sessions: SessionStore,
        downloads: Arc<DownloadManager>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            identity,
            sidecar,
            sessions,
            downloads,
            events,
            busy: AtomicBool::new(false),
            in_flight: Mutex::new(None),
            active_turn: Mutex::new(None),
            ui_control: Mutex::new(None),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// Starts one prompt. One turn may be in flight per application.
    pub async fn send_prompt(
        self: &Arc<Self>,
        session_id: &str,
        text: &str,
        attachments: Vec<DecodedAttachment>,
    ) -> Result<String, AppError> {
        if !is_valid_session_id(session_id) {
            return Err(AppError::configuration("Invalid session id."));
        }
        let text = text.trim();
        if text.is_empty() && attachments.is_empty() {
            return Err(AppError::configuration("The prompt cannot be empty."));
        }
        if text.chars().count() > PROMPT_TEXT_LIMIT {
            return Err(AppError::configuration("The prompt is too long."));
        }
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AppError::new(
                ErrorCode::Busy,
                "A response is already in progress. Wait for it to finish.",
            ));
        }

        let finish = || self.busy.store(false, Ordering::SeqCst);

        let Some(local_port) = self.sidecar.local_port().await else {
            finish();
            return Err(crate::errors::connection_not_ready());
        };

        for attachment in &attachments {
            if let Err(error) =
                self.sessions
                    .save_attachment(session_id, &attachment.meta.id, &attachment.bytes)
            {
                finish();
                return Err(error);
            }
        }

        let stored: Vec<StoredAttachment> = attachments
            .iter()
            .map(|attachment| StoredAttachment {
                id: attachment.meta.id.clone(),
                kind: attachment.kind.clone(),
                name: attachment.meta.name.clone(),
                mime: attachment.meta.mime.clone(),
                size: attachment.meta.size,
            })
            .collect();
        if let Err(error) = self.sessions.append_user_message(session_id, text, &stored) {
            finish();
            return Err(error);
        }
        let assistant = match self.sessions.begin_assistant_message(session_id) {
            Ok(message) => message,
            Err(error) => {
                finish();
                return Err(error);
            }
        };
        self.events.history_changed();

        let pending: Vec<PendingAttachment> = attachments
            .into_iter()
            .map(|attachment| PendingAttachment {
                id: attachment.meta.id,
                name: attachment.meta.name,
                mime: attachment.meta.mime,
                size: attachment.meta.size,
                data: attachment.bytes,
            })
            .collect();

        let request_id = Uuid::new_v4().to_string();
        self.set_active_turn(&request_id, session_id);
        let response_request_id = request_id.clone();
        let session_id = session_id.to_owned();
        let text = text.to_owned();
        let identity = self.identity.clone();
        let sessions = self.sessions.clone();
        let downloads = Arc::clone(&self.downloads);
        let events = Arc::clone(&self.events);
        let coordinator = Arc::clone(self);
        let assistant_id = assistant.id.clone();
        let assistant_for_callback = assistant_id.clone();
        let terminal = Arc::new(AtomicBool::new(false));
        let terminal_for_callback = Arc::clone(&terminal);
        let (ui_control, ui_responses) = ui_response_channel();
        *self
            .ui_control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ui_control);

        let handle = tauri::async_runtime::spawn(async move {
            let request_for_callback = request_id.clone();
            let session_for_callback = session_id.clone();
            let sessions_for_callback = sessions.clone();
            let downloads_for_callback = Arc::clone(&downloads);
            let events_for_callback = Arc::clone(&events);
            let mut matcher = ToolLineMatcher::new();

            let result = run_exchange_full(
                local_port,
                &identity,
                &session_id,
                &text,
                crate::client::ExchangeTimeouts::default(),
                &pending,
                move |frame| match frame {
                    ServerFrame::Start { .. } => {
                        events_for_callback.prompt_event(PromptEvent::Start {
                            request_id: request_for_callback.clone(),
                            session_id: session_for_callback.clone(),
                        });
                    }
                    ServerFrame::Delta { content } => {
                        for (mut call, line_index) in matcher.match_lines(&content) {
                            call.line_index = line_index as i64;
                            if let Ok(value) = serde_json::to_value(&call) {
                                let _ = sessions_for_callback.append_tool_call(
                                    &session_for_callback,
                                    &assistant_for_callback,
                                    value,
                                );
                            }
                            events_for_callback.prompt_event(PromptEvent::Tool {
                                request_id: request_for_callback.clone(),
                                session_id: session_for_callback.clone(),
                                id: call.id,
                                name: call.name,
                                arguments: call.arguments,
                                truncated: call.truncated,
                                line_index: line_index as i64,
                                content_offset: None,
                                mode: None,
                                title: call.title,
                                display: call.display,
                                ui_request_id: None,
                            });
                        }
                        sessions_for_callback.append_delta(
                            &session_for_callback,
                            &assistant_for_callback,
                            &content,
                        );
                        events_for_callback.prompt_event(PromptEvent::Delta {
                            request_id: request_for_callback.clone(),
                            content,
                        });
                    }
                    ServerFrame::Done { metadata } => {
                        terminal_for_callback.store(true, Ordering::SeqCst);
                        matcher.clear();
                        if let Some(metadata) = metadata.clone() {
                            let _ = sessions_for_callback.set_message_metadata(
                                &session_for_callback,
                                &assistant_for_callback,
                                metadata,
                            );
                        }
                        let _ = sessions_for_callback
                            .complete_assistant(&session_for_callback, &assistant_for_callback);
                        events_for_callback.prompt_event(PromptEvent::Done {
                            request_id: request_for_callback.clone(),
                            session_id: session_for_callback.clone(),
                            metadata,
                        });
                    }
                    ServerFrame::Error { message } => {
                        terminal_for_callback.store(true, Ordering::SeqCst);
                        matcher.clear();
                        let _ = sessions_for_callback.fail_assistant(
                            &session_for_callback,
                            &assistant_for_callback,
                            ErrorCode::Server,
                            &message,
                        );
                        events_for_callback.prompt_event(PromptEvent::Error {
                            request_id: request_for_callback.clone(),
                            session_id: session_for_callback.clone(),
                            code: ErrorCode::Server,
                            message,
                        });
                    }
                    ServerFrame::Tool(call) => {
                        if call.mode.is_some() {
                            // UI calls render as blocks, not progress lines.
                            if let Ok(value) = serde_json::to_value(&call) {
                                let _ = sessions_for_callback.append_tool_call(
                                    &session_for_callback,
                                    &assistant_for_callback,
                                    value,
                                );
                            }
                            events_for_callback.prompt_event(PromptEvent::Tool {
                                request_id: request_for_callback.clone(),
                                session_id: session_for_callback.clone(),
                                id: call.id,
                                name: call.name,
                                arguments: call.arguments,
                                truncated: call.truncated,
                                line_index: -1,
                                content_offset: None,
                                mode: call.mode,
                                title: call.title,
                                display: call.display,
                                ui_request_id: call.request_id,
                            });
                        } else {
                            matcher.push(call);
                        }
                    }
                    ServerFrame::ToolWait(control) => {
                        events_for_callback.prompt_event(PromptEvent::ToolWait {
                            request_id: request_for_callback.clone(),
                            session_id: session_for_callback.clone(),
                            ui_request_id: control.request_id,
                            tool_call_id: control.tool_call_id,
                            response_type: response_type_for(&control.mode),
                        });
                    }
                    ServerFrame::ToolResult(control) => {
                        events_for_callback.prompt_event(PromptEvent::ToolResult {
                            request_id: request_for_callback.clone(),
                            session_id: session_for_callback.clone(),
                            ui_request_id: control.request_id,
                            tool_call_id: control.tool_call_id,
                            result: None,
                        });
                    }
                    ServerFrame::FileRef(offer) => {
                        let stored = StoredFileRef {
                            id: offer.id.clone(),
                            tool_call_id: String::new(),
                            name: offer.name.clone(),
                            mime: offer.mime.clone(),
                            size: offer.size,
                            preview: offer.preview.clone(),
                        };
                        let _ = sessions_for_callback.append_file_ref(
                            &session_for_callback,
                            &assistant_for_callback,
                            stored,
                        );
                        downloads_for_callback.register_offer(offer.clone());
                        events_for_callback.prompt_event(PromptEvent::FileRef {
                            request_id: request_for_callback.clone(),
                            session_id: session_for_callback.clone(),
                            id: offer.id,
                            tool_call_id: String::new(),
                            name: offer.name,
                            mime: offer.mime,
                            size: offer.size,
                            preview: offer.preview,
                        });
                    }
                    ServerFrame::Unknown => {}
                },
                Some(ui_responses),
            )
            .await;

            if !terminal.load(Ordering::SeqCst) {
                let error = result.err().unwrap_or_else(|| {
                    AppError::new(
                        ErrorCode::ConnectionClosed,
                        "The turn ended before the terminal frame.",
                    )
                });
                let _ =
                    sessions.fail_assistant(&session_id, &assistant_id, error.code, &error.message);
                events.prompt_event(PromptEvent::Error {
                    request_id,
                    session_id,
                    code: error.code,
                    message: error.message,
                });
            }

            events.history_changed();
            coordinator.clear_turn();
            coordinator.busy.store(false, Ordering::SeqCst);
            *coordinator
                .ui_control
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            *coordinator
                .in_flight
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        });

        *self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handle);
        Ok(response_request_id)
    }

    /// Runs `/model <model> --provider <slug>` (with `--reasoning <mode>` when
    /// a mode is chosen) without touching the transcript or prompt events, and
    /// returns the gateway's reply text on success.
    pub async fn select_model(
        &self,
        session_id: &str,
        model: &str,
        provider: &str,
        mode: Option<&str>,
    ) -> Result<String, AppError> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AppError::new(
                ErrorCode::Busy,
                "A response is already in progress. Wait for it to finish.",
            ));
        }
        let Some(local_port) = self.sidecar.local_port().await else {
            self.busy.store(false, Ordering::SeqCst);
            return Err(crate::errors::connection_not_ready());
        };

        let text = model_switch_text(model, provider, mode);
        let mut reply = String::new();
        let mut failure = None;
        let mut done = false;
        let result = run_exchange(
            local_port,
            &self.identity,
            session_id,
            &text,
            |frame| match frame {
                ServerFrame::Delta { content } => reply.push_str(&content),
                ServerFrame::Done { .. } => done = true,
                ServerFrame::Error { message } => {
                    failure = Some(AppError::new(ErrorCode::Server, message));
                }
                ServerFrame::Start { .. } => {}
                _ => {}
            },
        )
        .await;
        self.busy.store(false, Ordering::SeqCst);

        if let Some(error) = failure {
            return Err(error);
        }
        result?;
        if !done {
            return Err(AppError::internal(
                "The model switch ended without a terminal response from the server.",
            ));
        }
        Ok(reply)
    }

    /// Cancels the active turn by aborting its connection task.
    pub fn cancel(&self) -> bool {
        let handle = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let Some(handle) = handle else {
            return false;
        };
        handle.abort();
        *self
            .ui_control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let turn = self.take_turn();
        self.sessions.interrupt_streaming();
        self.busy.store(false, Ordering::SeqCst);
        if let Some((request_id, session_id)) = turn {
            self.events.prompt_event(PromptEvent::Cancelled {
                request_id,
                session_id,
            });
        }
        self.events.history_changed();
        true
    }

    /// Sends one correlated UI answer on the active prompt connection.
    pub fn respond_ui(
        &self,
        request_id: &str,
        tool_call_id: &str,
        response_type: &str,
        payload: serde_json::Value,
    ) -> Result<(), AppError> {
        let sender = self
            .ui_control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .cloned()
            .ok_or_else(|| {
                AppError::new(ErrorCode::Busy, "No prompt is waiting for a UI response.")
            })?;
        sender
            .send(UiResponse {
                request_id: request_id.to_owned(),
                tool_call_id: tool_call_id.to_owned(),
                response_type: response_type.to_owned(),
                payload,
            })
            .map_err(|_| {
                AppError::new(
                    ErrorCode::ConnectionClosed,
                    "The prompt connection is no longer active.",
                )
            })
    }

    pub async fn shutdown(&self) {
        let handle = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            handle.abort();
        }
        self.sessions.interrupt_streaming();
        self.busy.store(false, Ordering::SeqCst);
    }

    fn set_active_turn(&self, request_id: &str, session_id: &str) {
        *self
            .active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((request_id.to_owned(), session_id.to_owned()));
    }

    fn clear_turn(&self) {
        *self
            .active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    fn take_turn(&self) -> Option<(String, String)> {
        self.active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

fn model_switch_text(model: &str, provider: &str, mode: Option<&str>) -> String {
    match mode {
        Some(mode) => format!("/model {model} --provider {provider} --reasoning {mode}"),
        None => format!("/model {model} --provider {provider}"),
    }
}

fn response_type_for(mode: &str) -> String {
    if mode == "render_spec" {
        "spec_validation".to_owned()
    } else {
        "answer".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str) -> ToolCall {
        ToolCall {
            id: Some(name.to_owned()),
            name: name.to_owned(),
            arguments: json!({}),
            truncated: false,
            line_index: -1,
            mode: None,
            title: None,
            display: None,
            request_id: None,
        }
    }

    #[test]
    fn matches_progress_tools_to_the_lines_that_follow_them() {
        let mut matcher = ToolLineMatcher::new();
        matcher.push(call("one"));
        matcher.push(call("two"));

        let first = matcher.match_lines("💻 Running one");
        assert_eq!(first.len(), 1);
        assert_eq!((first[0].0.name.as_str(), first[0].1), ("one", 0));

        let second = matcher.match_lines("\n💻 Running two");
        assert_eq!(second.len(), 1);
        assert_eq!((second[0].0.name.as_str(), second[0].1), ("two", 1));
    }

    #[test]
    fn counts_lines_across_deltas_split_mid_line() {
        let mut matcher = ToolLineMatcher::new();
        assert!(matcher.match_lines("first\nsec").is_empty());
        matcher.push(call("one"));
        assert!(matcher.match_lines("ond").is_empty());
        let matched = matcher.match_lines("\nthird");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].1, 2);
    }

    #[test]
    fn drops_pending_tools_past_the_cap() {
        let mut matcher = ToolLineMatcher::new();
        for _ in 0..=MAX_PENDING_TOOLS {
            matcher.push(call("one"));
        }
        assert!(matcher.match_lines("line\n").is_empty());
        matcher.push(call("two"));
        let matched = matcher.match_lines("💻 Running");
        assert_eq!(matched.len(), 1);
    }

    #[test]
    fn builds_the_model_switch_command_with_and_without_a_mode() {
        assert_eq!(
            model_switch_text("gpt-5.1", "openai", None),
            "/model gpt-5.1 --provider openai"
        );
        assert_eq!(
            model_switch_text("gpt-5.1", "openai", Some("thinking")),
            "/model gpt-5.1 --provider openai --reasoning thinking"
        );
    }
}
