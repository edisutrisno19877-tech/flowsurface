use data::chart::heatmap::{GroupedTrade, TradeBubbleConfig, TradeBubbleMode};
use exchange::unit::{Qty, qty};

use crate::widget::chart::heatmap::scene::depth_grid::HeatmapPalette;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CircleInstance {
    pub y_px: f32,
    pub x_bin_rel: i32,
    pub x_frac: f32,
    pub radius_px: f32,
    pub color: [f32; 4],
}

impl CircleInstance {
    const R_MIN_PX: f32 = 2.2;
    const R_MAX_PX: f32 = 28.0;
    const ALPHA: f32 = 0.84;
    const IMPACT_ALPHA: f32 = 0.96;

    fn radius(bubbles: TradeBubbleConfig, quantity: Qty, max_quantity: Qty) -> f32 {
        match bubbles.mode {
            TradeBubbleMode::Fixed => f32::from(bubbles.diameter_px) / 2.0,
            TradeBubbleMode::ByVolume => {
                let q = quantity.max(qty::Qty::ZERO).to_f64();
                let t = (q / max_quantity.to_scale_or_one()).clamp(0.0, 1.0) as f32;
                let scaled = t.sqrt();
                let scale = f32::from(bubbles.scale_pct) / 100.0;
                Self::R_MIN_PX + scaled * (Self::R_MAX_PX - Self::R_MIN_PX) * scale
            }
        }
    }

    pub fn from_trade(
        trade: &GroupedTrade,
        bucket: i64,
        ref_bucket: i64,
        y_px: f32,
        palette: &HeatmapPalette,
        max_trade_qty: Qty,
        bubbles: TradeBubbleConfig,
    ) -> Self {
        Self::from_trade_with_impact(
            trade,
            bucket,
            ref_bucket,
            y_px,
            palette,
            max_trade_qty,
            bubbles,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_trade_with_impact(
        trade: &GroupedTrade,
        bucket: i64,
        ref_bucket: i64,
        y_px: f32,
        palette: &HeatmapPalette,
        max_trade_qty: Qty,
        bubbles: TradeBubbleConfig,
        wall_impact: bool,
    ) -> Self {
        let x_bin_rel = (bucket - ref_bucket).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        let x_frac = 0.0;

        let base_r = Self::radius(bubbles, trade.qty, max_trade_qty);
        let radius_px = if wall_impact {
            (base_r * 1.10).min(Self::R_MAX_PX * 1.15)
        } else {
            base_r
        };

        let alpha = if wall_impact {
            Self::IMPACT_ALPHA
        } else {
            Self::ALPHA
        };

        let rgba = if trade.is_sell {
            [
                palette.sell_rgb[0],
                palette.sell_rgb[1],
                palette.sell_rgb[2],
                alpha,
            ]
        } else {
            [
                palette.buy_rgb[0],
                palette.buy_rgb[1],
                palette.buy_rgb[2],
                alpha,
            ]
        };

        Self {
            y_px,
            x_bin_rel,
            x_frac,
            radius_px,
            color: rgba,
        }
    }
}