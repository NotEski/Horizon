use super::*;

impl Game<'_> {
    /// Offer only the saving-world GUI; the save state machine does not read the answer.
    pub(in crate::game) fn native_closing_save_screen_draw(
        &self,
        operation: mod_api::ClosingSaveOperation,
        stage: mod_api::ClosingSaveStage,
        progress: Option<f32>,
        draw: &mut HudBatch,
        replacement: &mut Option<()>,
    ) {
        self.fire_closing_save_screen_draw(operation, stage, progress, draw, replacement);
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    
    
    
    








}
