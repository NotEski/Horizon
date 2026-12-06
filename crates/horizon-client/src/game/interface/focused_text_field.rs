//! The focused text box as `native_screen_char_typed_pre` hands it to a mod: a copy of its
//! `TextEdit`, whose edits go back through the box's own filter, length limit and responders.
//! The boxes with validators of their own (Options, World Options, the game rules, the block
//! editor) are not offered.
use super::{Game, Screen, control};
use horizon_client::{
    chat::Commands,
    screen_draw::{Measure, TextField},
    ui::EditBox,
};
use mod_api::client::widgets::TextEdit;

/// `edited`'s text and caret into `field`: the text as if typed over all of it, so the box's
/// filter and limit apply, and the positions kept within what it took.
fn edit_box(field: &mut EditBox, edited: &TextEdit) {
    if field.value != edited.value {
        field.select_all();
        field.insert_text(&edited.value);
    }
    field.set_cursor(edited.highlight, false);
    field.set_cursor(edited.cursor, true);
}

/// As `edit_box`, for the boxes that measure their text.
fn edit_text_field(field: &mut TextField, measure: &Measure<'_>, edited: &TextEdit) {
    if field.value != edited.value {
        field.move_cursor_to(measure, usize::MAX, false);
        field.move_cursor_to(measure, 0, true);
        field.insert_text(measure, &edited.value);
    }
    field.move_cursor_to(measure, edited.highlight, false);
    field.move_cursor_to(measure, edited.cursor, true);
}

/// The box's state, after `edited` if there is one.
fn visit_box(field: &mut EditBox, edited: Option<&TextEdit>) -> TextEdit {
    if let Some(edited) = edited {
        edit_box(field, edited);
    }
    field.edit.clone()
}

impl Game<'_> {
    /// The box a typed character goes to (`type_chars_into_screen`'s choice), as it stands
    /// after `edited` when there is one, whose responders then run.
    fn focused_text_edit(&mut self, edited: Option<&TextEdit>) -> Option<TextEdit> {
        if control::title_owns_text(&self.screen, self.title.is_some()) {
            let mut state = None;
            self.title
                .as_mut()?
                .edit_focused_text_field(|field| state = Some(visit_box(field, edited)));
            return state;
        }
        match self.screen {
            Screen::Chat | Screen::CommandBlock => {
                let measure = Measure(&self.gui.atlas.font);
                let commands = Commands {
                    dispatcher: super::chat::chat_tree(&self.remote),
                    registries: &self.ui.registries,
                };
                let screen = if self.screen == Screen::Chat {
                    self.ui.chat_screen.as_mut()?
                } else {
                    &mut self.command_block_screen.as_mut()?.command
                };
                if let Some(edited) = edited {
                    screen.edit_input(&measure, &commands, |field| {
                        edit_text_field(field, &measure, edited)
                    });
                }
                let field = &screen.input;
                let mut state = TextEdit::new(field.max_length);
                state.value.clone_from(&field.value);
                state.cursor = field.cursor;
                state.highlight = field.highlight;
                Some(state)
            }
            Screen::Social => {
                if edited.is_some() {
                    self.social.scroll = 0.0;
                }
                Some(visit_box(&mut self.social.search, edited))
            }
            Screen::DebugOptions => self
                .debug_options
                .as_mut()
                .filter(|screen| screen.search.focused)
                .map(|screen| visit_box(&mut screen.search, edited)),
            Screen::Inventory | Screen::Creative if self.mod_browser_typing() => {
                let state = visit_box(self.panel.search.as_mut()?, edited);
                if edited.is_some() {
                    self.mod_browser_text(None, false);
                }
                Some(state)
            }
            Screen::Inventory if self.recipe_search_focused() => {
                Some(visit_box(self.recipe_ui.search.as_mut()?, edited))
            }
            Screen::Inventory if self.station_typing() => {
                let state = visit_box(&mut self.station.as_mut()?.rename, edited);
                if edited.is_some() {
                    self.station_text(None, false);
                }
                Some(state)
            }
            Screen::Creative if self.creative_screen.tab().search && !self.creative_ignore_text => {
                if edited.is_some() {
                    self.creative_screen.scroll = 0.0;
                }
                Some(visit_box(&mut self.creative_screen.search, edited))
            }
            _ => None,
        }
    }
    /// `hear` with a copy of the focused box, `None` with no box to offer; what it leaves of
    /// the copy goes back to the box. `hear`'s answer is handed back.
    pub(super) fn with_focused_text_edit(
        &mut self,
        hear: impl FnOnce(&Self, &mut Option<TextEdit>) -> bool,
    ) -> bool {
        let before = self.focused_text_edit(None);
        let mut field = before.clone();
        let answer = hear(self, &mut field);
        if before.is_some()
            && field != before
            && let Some(edited) = &field
        {
            self.focused_text_edit(Some(edited));
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    
    
    use super::*;
    
    
    
    
    


    /// A mod's replacement is typed, not assigned: the box's filter and limit hold, its
    /// positions count scalars, and its limit is not the mod's to raise.
    #[test]
    fn a_replacement_keeps_the_box_filter_limit_and_scalar_positions() {
        let mut field = EditBox::new(0.0, 0.0, 100.0, 20.0);
        field.max_length = 4;
        field.set_value("a\u{1f600}b");
        let mut edited = field.edit.clone();
        edited.value = "a\n§\u{1f600}bcdef".into();
        edited.cursor = usize::MAX;
        edited.highlight = 1;
        edited.max_length = 100;
        let state = visit_box(&mut field, Some(&edited));
        // The limit counts UTF-16 units, while selection positions count scalars.
        assert_eq!(state.value, "a\u{1f600}b");
        assert_eq!((state.cursor, state.highlight), (3, 1));
        assert_eq!(state.max_length, 4);
    }

    /// Only the caret moved: the text is left alone, even one the filter would refuse.
    #[test]
    fn a_caret_move_leaves_the_text() {
        let mut field = EditBox::new(0.0, 0.0, 100.0, 20.0);
        field.value = "a§b".into();
        let mut edited = field.edit.clone();
        edited.cursor = 1;
        edited.highlight = 3;
        let state = visit_box(&mut field, Some(&edited));
        assert_eq!(state.value, "a§b");
        assert_eq!((state.cursor, state.highlight), (1, 3));
    }
}
