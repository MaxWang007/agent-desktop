//! The lifecycle of this process's accessibility bus client.
//!
//! A client is `Listening` once it has announced itself to the registry, which
//! Chromium-family applications need before they report the active window.
//! A probe only asks whether the registry answers, so it never announces and
//! never becomes the cached client. Safety property: a process whose events
//! are only probes and losses never sends `RegisterEvent`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientState {
    Closed,
    Listening,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientEvent {
    Read,
    Probe,
    RegistryReplaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientAction {
    None,
    OpenAnnounced,
    OpenSilent,
    Announce,
}

impl ClientAction {
    pub(crate) fn announces(self) -> bool {
        matches!(self, Self::OpenAnnounced | Self::Announce)
    }
}

/// The one transition function: what to do for `event` in `state`, and the
/// state that follows.
pub(crate) fn next(state: ClientState, event: ClientEvent) -> (ClientAction, ClientState) {
    use ClientAction::{Announce, None as Nothing, OpenAnnounced, OpenSilent};
    use ClientEvent::{Probe, Read, RegistryReplaced};
    use ClientState::{Closed, Listening};
    match (state, event) {
        (Closed, Read) => (OpenAnnounced, Listening),
        (Closed, Probe) => (OpenSilent, Closed),
        (Closed, RegistryReplaced) => (Nothing, Closed),
        (Listening, Read | Probe) => (Nothing, Listening),
        (Listening, RegistryReplaced) => (Announce, Listening),
    }
}

#[cfg(test)]
#[path = "client_lifecycle_tests.rs"]
mod tests;
