use super::Game;

impl Game<'_> {
    /// The normal hotbar's attack indicator progress before validation and layout.
    pub(in crate::game) fn native_hotbar_attack_indicator_progress(&self, progress: &mut f32) {
        self.fire_hotbar_attack_indicator_progress(progress);
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    



}
