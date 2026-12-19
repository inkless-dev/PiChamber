//! String unions from the TypeScript protocol.
//!
//! Every union decodes values it does not know into `Other(String)` and
//! encodes them back verbatim, so a newer server never fails a decode and a
//! value round-trips unchanged.

use std::fmt;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// Declares a string enum with an `Other(String)` fallback.
macro_rules! string_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $wire:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant,)+
            /// A value this build does not know (forward compatibility).
            Other(String),
        }

        impl $name {
            /// The wire spelling.
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $wire,)+
                    Self::Other(value) => value,
                }
            }

            /// Parse a wire value; unknown values become `Other`.
            pub fn from_wire(value: &str) -> Self {
                match value {
                    $($wire => Self::$variant,)+
                    other => Self::Other(other.to_owned()),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = $name;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("a string")
                    }
                    fn visit_str<E: de::Error>(self, value: &str) -> Result<$name, E> {
                        Ok($name::from_wire(value))
                    }
                }
                deserializer.deserialize_str(V)
            }
        }
    };
}

string_enum!(
    /// `PiErrorCode`. The server also emits codes outside the TS union
    /// (`CONTROL_UNAVAILABLE`, `PACKAGE_PINNED`, ...); those land in `Other`.
    ErrorCode {
        DaemonUnavailable = "DAEMON_UNAVAILABLE",
        DaemonAuthFailed = "DAEMON_AUTH_FAILED",
        DaemonRequestFailed = "DAEMON_REQUEST_FAILED",
        DaemonTimeout = "DAEMON_TIMEOUT",
        DaemonStarting = "DAEMON_STARTING",
        DaemonProtocolMismatch = "DAEMON_PROTOCOL_MISMATCH",
        InvalidArgument = "INVALID_ARGUMENT",
        InvalidSession = "INVALID_SESSION",
        SessionCreateCancelled = "SESSION_CREATE_CANCELLED",
        InvalidPrompt = "INVALID_PROMPT",
        SessionBusy = "SESSION_BUSY",
        StaleStreamEpoch = "STALE_STREAM_EPOCH",
        OperationPayloadMismatch = "OPERATION_PAYLOAD_MISMATCH",
        OperationExpired = "OPERATION_EXPIRED",
        SessionNotRunning = "SESSION_NOT_RUNNING",
        InvalidModel = "INVALID_MODEL",
        SessionInterrupted = "SESSION_INTERRUPTED",
        SessionTreeNotFound = "SESSION_TREE_NOT_FOUND",
        ProviderNotFound = "PROVIDER_NOT_FOUND",
        ProviderAuthRequired = "PROVIDER_AUTH_REQUIRED",
        ProjectUntrusted = "PROJECT_UNTRUSTED",
        PiSettingsInvalid = "PI_SETTINGS_INVALID",
        PiModelConfigInvalid = "PI_MODEL_CONFIG_INVALID",
        ResourceNotFound = "RESOURCE_NOT_FOUND",
        AttachmentFailed = "ATTACHMENT_FAILED",
        AttachmentTooLarge = "ATTACHMENT_TOO_LARGE",
        AttachmentMissing = "ATTACHMENT_MISSING",
        DaemonEndpointUnverified = "DAEMON_ENDPOINT_UNVERIFIED",
        DaemonCredentialUnavailable = "DAEMON_CREDENTIAL_UNAVAILABLE",
        DaemonOwnershipMismatch = "DAEMON_OWNERSHIP_MISMATCH",
        DaemonProfileInUse = "DAEMON_PROFILE_IN_USE",
        DaemonLockUnavailable = "DAEMON_LOCK_UNAVAILABLE",
        DaemonLockTimeout = "DAEMON_LOCK_TIMEOUT",
        MalformedDaemonResponse = "MALFORMED_DAEMON_RESPONSE",
        DaemonResponseTooLarge = "DAEMON_RESPONSE_TOO_LARGE",
        MalformedSessionJsonl = "MALFORMED_SESSION_JSONL",
        SessionJsonlUnreadable = "SESSION_JSONL_UNREADABLE",
        SessionInUse = "SESSION_IN_USE",
        SessionLeaseUnavailable = "SESSION_LEASE_UNAVAILABLE",
        EngineUnsupportedOperation = "ENGINE_UNSUPPORTED_OPERATION",
        RuntimeDisposalFailed = "RUNTIME_DISPOSAL_FAILED",
        ArchiveMetadataInvalid = "ARCHIVE_METADATA_INVALID",
        AssistantError = "ASSISTANT_ERROR",
        SandboxUnavailable = "SANDBOX_UNAVAILABLE",
        InvalidSandboxSetting = "INVALID_SANDBOX_SETTING",
        ProjectNotFound = "PROJECT_NOT_FOUND",
    }
);

string_enum!(
    /// `PiThinkingLevel`.
    ThinkingLevel {
        Off = "off",
        Minimal = "minimal",
        Low = "low",
        Medium = "medium",
        High = "high",
        Xhigh = "xhigh",
        Max = "max",
    }
);

string_enum!(
    /// `PiSessionLifecycleState`.
    LifecycleState {
        Idle = "idle",
        Busy = "busy",
        Retry = "retry",
        Error = "error",
        Interrupted = "interrupted",
    }
);

string_enum!(
    /// Tool execution state (`PiToolPart.state`, `PiToolUpdatePayload.state`).
    ToolState {
        Pending = "pending",
        Running = "running",
        Completed = "completed",
        Error = "error",
        Cancelled = "cancelled",
    }
);

string_enum!(
    /// `PiMessageStartPayload.role`.
    MessageRole {
        Assistant = "assistant",
        User = "user",
    }
);

string_enum!(
    /// `PiPendingInputKind`. The server normalizes unknown kinds to `input`.
    PendingInputKind {
        Input = "input",
        Approval = "approval",
    }
);

string_enum!(
    /// `PiCompactionPhase`.
    CompactionPhase {
        Running = "running",
        Retrying = "retrying",
        Completed = "completed",
        Failed = "failed",
        Aborted = "aborted",
    }
);

string_enum!(
    /// `PiCompactionReason`.
    CompactionReason {
        Manual = "manual",
        Threshold = "threshold",
        Overflow = "overflow",
    }
);

string_enum!(
    /// `PiBashExecution.phase`.
    BashPhase {
        Running = "running",
        Completed = "completed",
        Cancelled = "cancelled",
        Failed = "failed",
    }
);

string_enum!(
    /// `session.interrupted` reason.
    InterruptReason {
        DaemonRestart = "daemon-restart",
        DaemonCrash = "daemon-crash",
        RuntimeChange = "runtime-change",
        UserAbort = "user-abort",
        Unknown = "unknown",
    }
);

string_enum!(
    /// `extension.notify` level.
    NotifyLevel {
        Info = "info",
        Warning = "warning",
        Error = "error",
    }
);

string_enum!(
    /// `extension.editor` mode.
    EditorMode {
        Set = "set",
        Paste = "paste",
    }
);

string_enum!(
    /// Widget placement.
    WidgetPlacement {
        AboveEditor = "aboveEditor",
        BelowEditor = "belowEditor",
    }
);

string_enum!(
    /// `PiExtensionDialogPayload.method`.
    DialogMethod {
        Select = "select",
        Confirm = "confirm",
        Input = "input",
        Editor = "editor",
        Form = "form",
        Choose = "choose",
    }
);

string_enum!(
    /// `extension.dialog.dismiss` reason.
    DialogDismissReason {
        Answered = "answered",
        Cancelled = "cancelled",
        Timeout = "timeout",
        Aborted = "aborted",
        SessionClosed = "session-closed",
        DaemonStopped = "daemon-stopped",
    }
);

string_enum!(
    /// `PiExtensionFormField.type`.
    FormFieldType {
        Text = "text",
        Textarea = "textarea",
        Number = "number",
        Select = "select",
        Checkbox = "checkbox",
    }
);

string_enum!(
    /// `PiExtensionPanelPayload.attention`.
    PanelAttention {
        Warning = "warning",
        Error = "error",
    }
);

string_enum!(
    /// `PiExtensionSurfaceMeta.mode`.
    SurfaceMode {
        Inline = "inline",
        Overlay = "overlay",
    }
);

string_enum!(
    /// `PiExtensionSurfaceBlocked.kind`.
    SurfaceBlockedKind {
        Permission = "permission",
        Question = "question",
        Auth = "auth",
    }
);

string_enum!(
    /// `extension.custom.dismiss` reason.
    SurfaceDismissReason {
        Done = "done",
        Cancelled = "cancelled",
        SessionClosed = "session-closed",
        Reload = "reload",
        DaemonStopped = "daemon-stopped",
    }
);

string_enum!(
    /// `session.model` source.
    ModelSource {
        Extension = "extension",
    }
);

string_enum!(
    /// `PiSendKind`.
    SendKind {
        Prompt = "prompt",
        Steer = "steer",
        FollowUp = "followUp",
    }
);

string_enum!(
    /// `PiCommand.source`.
    CommandSource {
        Prompt = "prompt",
        Extension = "extension",
        Skill = "skill",
    }
);

string_enum!(
    /// `PiRuntimeHealth.state`.
    RuntimeState {
        Ready = "ready",
        Unavailable = "unavailable",
    }
);

string_enum!(
    /// `PiSessionPendingSwitch.to`.
    SandboxMode {
        Nono = "nono",
        Off = "off",
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_values_round_trip() {
        let level: ThinkingLevel = serde_json::from_str("\"ultra\"").unwrap();
        assert_eq!(level, ThinkingLevel::Other("ultra".into()));
        assert_eq!(serde_json::to_string(&level).unwrap(), "\"ultra\"");
        let known: SendKind = serde_json::from_str("\"followUp\"").unwrap();
        assert_eq!(known, SendKind::FollowUp);
        assert_eq!(known.to_string(), "followUp");
    }
}
