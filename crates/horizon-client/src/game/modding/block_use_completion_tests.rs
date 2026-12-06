use super::*;
use std::cell::{Cell, RefCell};

thread_local! {
    static CAPTURE: Cell<bool> = const { Cell::new(false) };
    static SEEN: RefCell<Vec<(String, Option<ItemStack>)>> = const { RefCell::new(Vec::new()) };
}
pub(super) fn record(name: &str, stack: Option<&ItemStack>) {
    if CAPTURE.get() {
        SEEN.with_borrow_mut(|seen| seen.push((name.to_owned(), stack.cloned())));
    }
}




