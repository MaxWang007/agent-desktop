/// What the window manager lets the user do with a window, read from
/// `_NET_WM_ALLOWED_ACTIONS`. A field is `None` when the manager set no list,
/// which is no evidence either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AllowedActions {
    pub(crate) maximize: Option<bool>,
    pub(crate) resize: Option<bool>,
}

impl AllowedActions {
    /// The permissions a property carries, given the atoms of maximize
    /// horizontally, maximize vertically and resize. An absent property, one
    /// of another width or one cut short is unknown. A listed property names
    /// exactly what is allowed.
    pub(in crate::system::x11) fn decode(
        format: u8,
        value: &[u8],
        bytes_after: u32,
        wanted: [u32; 3],
    ) -> Self {
        if format == 0 && value.is_empty() {
            return Self::default();
        }
        let Some(listed) = super::super::control_display::longs(format, value, bytes_after) else {
            return Self::default();
        };
        let [horizontal, vertical, resize] = wanted.map(|atom| listed.contains(&atom));
        Self {
            maximize: Some(horizontal && vertical),
            resize: Some(resize),
        }
    }
}

#[cfg(test)]
#[path = "allowed_actions_tests.rs"]
mod tests;
