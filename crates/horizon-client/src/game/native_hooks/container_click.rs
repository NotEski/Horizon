use super::*;

/// The hook points. Each does nothing in Horizon.
impl Game<'_> {
    /// `player` clicked slot `slot` of window `window` (0: their inventory menu, else an open
    /// block container) with `button` and click type `mode`, before the click runs
    /// (`handleContainerClick`). `carried` is their cursor stack and `clicked` the stack their
    /// client was last sent for that slot. Set `canceled` and the click changes nothing: the
    /// menu and the cursor are sent again. Their state is swapped in. Server-side.
    pub(in crate::game) fn native_container_click(
        &mut self,
        call: mod_api::__private::ContainerClickCall<'_>,
    ) {
        self.fire_container_click(call);
    }
}

