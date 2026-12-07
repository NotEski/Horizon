use super::*;

/// The hook points. Each does nothing in Horizon.
impl Game<'_> {
    /// `player` selected offer `index` in the trading screen window `window`, a screen a mod
    /// opened with no villager behind it. The screen has updated. Their state is not swapped in.
    /// Server-side.
    pub(in crate::game) fn native_merchant_trade_selected(
        &mut self,
        call: mod_api::__private::MerchantTradeSelectedCall,
    ) {
        self.fire_merchant_trade_selected(call);
    }
}
