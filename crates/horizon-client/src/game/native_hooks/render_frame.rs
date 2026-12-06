use super::*;

impl Game<'_> {
    pub(in crate::game) fn native_render_frame(&self, gui_only: &mut bool) {
        self.fire_render_frame(gui_only);
    }
}

#[cfg(test)]
mod tests {
    
    
    
    



}
