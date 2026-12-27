use super::super::interaction::LayerContext;
use super::super::painting::PaintInputs;
use super::LayerPaintPhase;
use crate::widget::chart::kline::footprint::{self, PixelRows};
use crate::widget::chart::kline::painting::PixelGeometry;
use crate::widget::chart::kline::scene::Scene;
use crate::widget::resolve_theme_color;
use data::chart::Basis;
use data::chart::kline::footprint::ClusterKind;
use data::chart::kline::poc::{NPoc, PocFillAt};
use data::chart::kline::drawing::VolumeProfileMode;
use data::chart::kline::{
    KlineStudy, ProfileDistribution, RecurringKlineProfileIndex, StudyDataSource,
    VolumeProfileColorConfig, VolumeProfileColorSlot, VolumeProfileSchedule,
};
use data::config::theme::ACCENT_COUNT;
use exchange::unit::{PriceStep, Qty};
use exchange::{TickerInfo, Timeframe, UnixMs};
use iced::theme::palette::Extended;
use iced::widget::canvas;
use iced::{Color, Point, Size};
use std::collections::BTreeMap;
use std::{cell::RefCell, sync::Arc};

const VALUE_AREA_PCT: f64 = 0.70;
const VOLUME_WIDTH_FRAC: f32 = 0.68;
const DELTA_WIDTH_FRAC: f32 = 0.32;

fn format_price_tag(prefix: &str, price: f32) -> String {
    let abs = (price as f64).abs();
    let raw = if abs >= 1_000.0 {
        format!("{abs:.1}")
    } else if abs >= 1.0 {
        format!("{abs:.2}")
    } else {
        format!("{abs:.4}")
    };
    let (int_part, frac_part) = raw.split_once('.').unwrap_or((raw.as_str(), ""));
    let mut with_commas = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (i, ch) in int_part.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            with_commas.push(',');
        }
        with_commas.push(ch);
    }
    let int_fmt: String = with_commas.chars().rev().collect();
    let sign = if price < 0.0 { "-" } else { "" };
    if frac_part.is_empty() {
        format!("{prefix} {sign}{int_fmt}")
    } else {
        format!("{prefix} {sign}{int_fmt}.{frac_part}")
    }
}

fn draw_price_tag(
    frame: &mut PaintInputs,
    x: f32,
    y: f32,
    label: String,
    text_color: Color,
    plot_right: f32,
    plot_top: f32,
    plot_bottom: f32,
) {
    let font_size = 9.5_f32;
    let pill_w = label.len() as f32 * 5.8 + 8.0;
    let pill_h = 13.0_f32;
    let px = x.min((plot_right - pill_w - 2.0).max(x));
    let py = (y - pill_h - 1.5).clamp(
        plot_top + 1.0,
        (plot_bottom - pill_h - 1.0).max(plot_top + 1.0),
    );
    frame.fill_rectangle(
        Point::new(px, py),
        Size::new(pill_w, pill_h),
        Color::from_rgba(0.05, 0.06, 0.09, 0.80),
    );
    frame.fill_text(canvas::Text {
        content: label,
        position: Point::new(px + 4.0, py + 1.0),
        color: text_color,
        size: font_size.into(),
        ..canvas::Text::default()
    });
}

#[derive(Clone, Copy)]
pub struct ProfileBarSource<'a> {
    pub retained: (UnixMs, UnixMs),
    pub bars: &'a data::store::Candles,
}

#[derive(PartialEq)]
struct VisibleProfileKey {
    source: (u64, u64, (UnixMs, UnixMs)),
    ticker: TickerInfo,
    basis: Basis,
    earliest: UnixMs,
    latest: UnixMs,
    tick_size: PriceStep,
}

struct VisibleProfile {
    key: VisibleProfileKey,
    distribution: Option<Arc<ProfileDistribution>>,
}

#[derive(Default)]
pub struct VolumeProfileState {
    visible: RefCell<Option<VisibleProfile>>,
}

impl VolumeProfileState {
    fn resolve(
        &self,
        key: VisibleProfileKey,
        calculate: impl FnOnce() -> Option<ProfileDistribution>,
    ) -> Option<Arc<ProfileDistribution>> {
        let mut cached = self.visible.borrow_mut();
        if cached.as_ref().is_none_or(|profile| profile.key != key) {
            *cached = Some(VisibleProfile {
                key,
                distribution: calculate().map(Arc::new),
            });
        }
        cached.as_ref()?.distribution.clone()
    }
}

pub struct VolumeProfileObject<'a> {
    studies: Vec<KlineStudy>,
    profile_bars: Option<ProfileBarSource<'a>>,
    recurring_profiles: &'a BTreeMap<Timeframe, RecurringKlineProfileIndex>,
}

impl<'a> VolumeProfileObject<'a> {
    pub fn new(
        studies: Vec<KlineStudy>,
        profile_bars: Option<ProfileBarSource<'a>>,
        recurring_profiles: &'a BTreeMap<Timeframe, RecurringKlineProfileIndex>,
    ) -> Self {
        Self {
            studies,
            profile_bars,
            recurring_profiles,
        }
    }

    pub(super) fn paint(
        &self,
        phase: LayerPaintPhase,
        context: LayerContext<'_>,
        state: &VolumeProfileState,
        frame: &mut PaintInputs,
        palette: &Extended,
        accents: &[iced::Color; ACCENT_COUNT],
        pixels: PixelGeometry,
    ) {
        if phase == LayerPaintPhase::BeforeIndicators {
            self.fill_volume_profile_overlay(frame, context, state, palette, accents, pixels);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_profile_distribution(
        &self,
        frame: &mut PaintInputs,
        scene: &Scene,
        palette: &Extended,
        generated_accents: &[iced::Color; ACCENT_COUNT],
        distribution: &ProfileDistribution,
        colors: VolumeProfileColorConfig,
        profile_edge: f32,
        profile_width: f32,
        bar_alpha: f32,
        opacity_scale: f32,
        line_start: f32,
        segment_end_x: f32,
        naked_line_end: f32,
        grow_right: bool,
        pixels: PixelGeometry,
    ) {
        let tick_size = distribution.price_step;
        let max_qty = distribution.max_qty.to_f64();
        if max_qty <= 0.0 || distribution.levels.is_empty() {
            return;
        }

        let anchor = scene
            .primary
            .series_percent_anchors
            .first()
            .copied()
            .flatten();
        let min_row_height = pixels.logical_width_from_physical(1);
        let plot = *scene.primary_plot();
        let plot_top = plot.y;
        let plot_bottom = plot.y + plot.height;

        // Multi-mode Volume Profile palette
        let mode = colors.mode;
        let vol_alpha = (bar_alpha * 1.15).clamp(0.42, 0.90);
        let delta_alpha = (bar_alpha * 1.25).clamp(0.52, 0.95);
        let va_orange = Color::from_rgba(1.0, 0.54, 0.14, vol_alpha);
        let tail_yellow = Color::from_rgba(0.95, 0.79, 0.22, vol_alpha * 0.80);
        let buy_green_va = Color::from_rgba(0.14, 0.84, 0.52, vol_alpha);
        let buy_green_tail = Color::from_rgba(0.14, 0.84, 0.52, vol_alpha * 0.58);
        let sell_red_va = Color::from_rgba(0.94, 0.28, 0.34, vol_alpha);
        let sell_red_tail = Color::from_rgba(0.94, 0.28, 0.34, vol_alpha * 0.58);
        let delta_pos_cyan = Color::from_rgba(0.16, 0.72, 1.0, delta_alpha);
        let delta_neg_purple = Color::from_rgba(0.66, 0.34, 0.98, delta_alpha);
        let poc_magenta = Color::from_rgba(0.98, 0.22, 0.74, (0.92 * opacity_scale).clamp(0.55, 1.0));
        let va_line_color = Color::from_rgba(1.0, 0.76, 0.24, (0.72 * opacity_scale).clamp(0.35, 0.85));
        let frame_line_color = Color::from_rgba(0.72, 0.78, 0.88, (0.32 * opacity_scale).clamp(0.15, 0.45));
        let lvn_fill_color = Color::from_rgba(0.86, 0.78, 0.24, (0.14 * opacity_scale).clamp(0.06, 0.22));
        let lvn_border_color = Color::from_rgba(0.95, 0.86, 0.34, (0.42 * opacity_scale).clamp(0.20, 0.55));

        let va_prices = distribution.value_area(VALUE_AREA_PCT);
        let va_y_bounds = va_prices.and_then(|(val, vah)| {
            let y_val = scene.map_primary_plot_with_anchor_f32(val.to_f32_lossy(), anchor);
            let y_vah = scene.map_primary_plot_with_anchor_f32(vah.to_f32_lossy(), anchor);
            (y_val.is_finite() && y_vah.is_finite()).then(|| (y_val.min(y_vah), y_val.max(y_vah)))
        });

        let vol_max_w = (profile_width * VOLUME_WIDTH_FRAC).max(min_row_height);
        let delta_max_w = (profile_width * DELTA_WIDTH_FRAC).max(min_row_height);
        let half_w = (profile_width * 0.50).max(min_row_height);
        let spine_x = match mode {
            VolumeProfileMode::MirroredVolumeDelta => {
                if grow_right {
                    profile_edge + delta_max_w
                } else {
                    profile_edge - delta_max_w
                }
            }
            VolumeProfileMode::TotalVolume | VolumeProfileMode::BuySellSplit => profile_edge,
            VolumeProfileMode::BidAskMirrored | VolumeProfileMode::DeltaOnly => {
                if grow_right {
                    profile_edge + half_w
                } else {
                    profile_edge - half_w
                }
            }
        };

        let zone_left = if grow_right {
            spine_x
        } else {
            plot.x
        };
        let zone_right = if grow_right {
            segment_end_x.min(plot.x + plot.width)
        } else {
            spine_x
        };

        // 1. Translucent LVN reaction band extending across the session
        if let Some(zone_span) = pixels.positive_x_span(zone_left, zone_right) {
            for (lvn_lo, lvn_hi) in distribution.lvn_zones(1) {
                let y1 = scene.map_primary_plot_with_anchor_f32(lvn_lo.to_f32_lossy(), anchor);
                let y2 = scene.map_primary_plot_with_anchor_f32(lvn_hi.to_f32_lossy(), anchor);
                if !y1.is_finite() || !y2.is_finite() {
                    continue;
                }
                let pad = (footprint::row_height(scene, lvn_lo, tick_size, anchor).abs() * 0.5)
                    .max(min_row_height);
                let top = (y1.min(y2) - pad).clamp(plot_top, plot_bottom);
                let bot = (y1.max(y2) + pad).clamp(plot_top, plot_bottom);
                if bot - top >= min_row_height {
                    let y_span = pixels.snapped_y_span(top, bot);
                    frame.fill_rectangle(
                        Point::new(zone_span.start, y_span.start),
                        Size::new(zone_span.size, y_span.size),
                        lvn_fill_color,
                    );
                    let border_h = min_row_height.max(1.0);
                    frame.fill_rectangle(
                        Point::new(zone_span.start, y_span.start),
                        Size::new(zone_span.size, border_h),
                        lvn_border_color,
                    );
                    frame.fill_rectangle(
                        Point::new(zone_span.start, (y_span.start + y_span.size - border_h).max(y_span.start)),
                        Size::new(zone_span.size, border_h),
                        lvn_border_color,
                    );
                }
            }
        }

        // 2. Mirrored Volume (Orange/Yellow) + Delta (Cyan/Purple) bars
        let body_left = if grow_right {
            profile_edge
        } else {
            profile_edge - profile_width
        };
        if profile_width > 0.0
            && body_left < plot.x + plot.width
            && body_left + profile_width > plot.x
        {
            let rows =
                footprint::coalesce_price_rows(scene, tick_size, anchor, pixels).then(|| {
                    let mut rows = PixelRows::new(*scene.primary_plot(), pixels);
                    for level in &distribution.levels {
                        rows.add(
                            scene.map_primary_plot_with_anchor_f32(
                                level.price.to_f32_lossy(),
                                anchor,
                            ),
                            level.positive_qty,
                            level.negative_qty,
                        );
                    }
                    rows
                });

            let mut row_items: Vec<(f32, f32, Qty, Qty)> = Vec::new();
            let mut eff_max_qty = rows.as_ref().map_or(max_qty, |rows| {
                let coalesced_max = rows.max_qty(ClusterKind::VolumeProfile).to_f64();
                if coalesced_max > 0.0 {
                    coalesced_max
                } else {
                    max_qty
                }
            });
            let mut max_abs_delta = 0.0_f64;
            let mut max_side_qty = 0.0_f64;

            if let Some(rows) = rows {
                for (y, positive, negative) in rows.rows() {
                    let p = positive.to_f64();
                    let n = negative.to_f64();
                    let total = p + n;
                    eff_max_qty = eff_max_qty.max(total);
                    max_abs_delta = max_abs_delta.max((p - n).abs());
                    max_side_qty = max_side_qty.max(p.max(n));
                    row_items.push((y, rows.bucket_height, positive, negative));
                }
            } else {
                for level in &distribution.levels {
                    let y =
                        scene.map_primary_plot_with_anchor_f32(level.price.to_f32_lossy(), anchor);
                    let h = footprint::row_height(scene, level.price, tick_size, anchor);
                    let p = level.positive_qty.to_f64();
                    let n = level.negative_qty.to_f64();
                    max_abs_delta = max_abs_delta.max((p - n).abs());
                    max_side_qty = max_side_qty.max(p.max(n));
                    row_items.push((y, h, level.positive_qty, level.negative_qty));
                }
            }

            let mut min_bar_y = f32::INFINITY;
            let mut max_bar_y = f32::NEG_INFINITY;

            for (y, raw_h, positive, negative) in row_items {
                let row_height = raw_h.abs().max(min_row_height);
                let row_top = y - row_height * 0.5;
                let row_bottom = row_top + row_height;
                if !y.is_finite() || row_bottom < plot_top || row_top > plot_bottom {
                    continue;
                }
                let pos_f = positive.to_f64();
                let neg_f = negative.to_f64();
                let total_qty = pos_f + neg_f;
                if total_qty <= 0.0 {
                    continue;
                }

                min_bar_y = min_bar_y.min(row_top.max(plot_top));
                max_bar_y = max_bar_y.max(row_bottom.min(plot_bottom));

                let row_span = pixels.snapped_y_span(
                    row_top,
                    row_top + (row_height - min_row_height).max(min_row_height),
                );

                let in_va = va_y_bounds.is_none_or(|(va_top, va_bot)| {
                    y >= va_top - row_height * 0.5 && y <= va_bot + row_height * 0.5
                });

                match mode {
                    VolumeProfileMode::MirroredVolumeDelta => {
                        let vol_color = if in_va { va_orange } else { tail_yellow };
                        let vol_w = vol_max_w * (total_qty / eff_max_qty).clamp(0.0, 1.0) as f32;
                        if vol_w > 0.0 {
                            let (v_start, v_end) = if grow_right {
                                (spine_x, spine_x + vol_w)
                            } else {
                                (spine_x - vol_w, spine_x)
                            };
                            let v_span = pixels.snapped_x_span(v_start, v_end);
                            frame.fill_rectangle(
                                Point::new(v_span.start, row_span.start),
                                Size::new(v_span.size, row_span.size),
                                vol_color,
                            );
                        }
                        if max_abs_delta > 0.0 {
                            let net_delta = pos_f - neg_f;
                            let delta_w = delta_max_w
                                * (net_delta.abs() / max_abs_delta).clamp(0.0, 1.0) as f32;
                            if delta_w >= min_row_height {
                                let d_color = if net_delta >= 0.0 {
                                    delta_pos_cyan
                                } else {
                                    delta_neg_purple
                                };
                                let (d_start, d_end) = if grow_right {
                                    (spine_x - delta_w, spine_x)
                                } else {
                                    (spine_x, spine_x + delta_w)
                                };
                                let d_span = pixels.snapped_x_span(d_start, d_end);
                                frame.fill_rectangle(
                                    Point::new(d_span.start, row_span.start),
                                    Size::new(d_span.size, row_span.size),
                                    d_color,
                                );
                            }
                        }
                    }
                    VolumeProfileMode::TotalVolume => {
                        let vol_color = if in_va { va_orange } else { tail_yellow };
                        let vol_w =
                            profile_width * (total_qty / eff_max_qty).clamp(0.0, 1.0) as f32;
                        if vol_w > 0.0 {
                            let (v_start, v_end) = if grow_right {
                                (spine_x, spine_x + vol_w)
                            } else {
                                (spine_x - vol_w, spine_x)
                            };
                            let v_span = pixels.snapped_x_span(v_start, v_end);
                            frame.fill_rectangle(
                                Point::new(v_span.start, row_span.start),
                                Size::new(v_span.size, row_span.size),
                                vol_color,
                            );
                        }
                    }
                    VolumeProfileMode::BuySellSplit => {
                        let buy_color = if in_va { buy_green_va } else { buy_green_tail };
                        let sell_color = if in_va { sell_red_va } else { sell_red_tail };
                        let total_w =
                            profile_width * (total_qty / eff_max_qty).clamp(0.0, 1.0) as f32;
                        if total_w > 0.0 {
                            let (t_start, t_end) = if grow_right {
                                (spine_x, spine_x + total_w)
                            } else {
                                (spine_x - total_w, spine_x)
                            };
                            let t_span = pixels.snapped_x_span(t_start, t_end);
                            let sell_w =
                                t_span.size * (neg_f / total_qty).clamp(0.0, 1.0) as f32;
                            let buy_w = (t_span.size - sell_w).max(0.0);
                            if sell_w > 0.0 {
                                frame.fill_rectangle(
                                    Point::new(t_span.start, row_span.start),
                                    Size::new(sell_w, row_span.size),
                                    sell_color,
                                );
                            }
                            if buy_w > 0.0 {
                                frame.fill_rectangle(
                                    Point::new(t_span.start + sell_w, row_span.start),
                                    Size::new(buy_w, row_span.size),
                                    buy_color,
                                );
                            }
                        }
                    }
                    VolumeProfileMode::BidAskMirrored => {
                        if max_side_qty > 0.0 {
                            let buy_color = if in_va { buy_green_va } else { buy_green_tail };
                            let sell_color = if in_va { sell_red_va } else { sell_red_tail };
                            let buy_w = half_w * (pos_f / max_side_qty).clamp(0.0, 1.0) as f32;
                            let sell_w = half_w * (neg_f / max_side_qty).clamp(0.0, 1.0) as f32;
                            if buy_w >= min_row_height {
                                let b_span = pixels.snapped_x_span(spine_x, spine_x + buy_w);
                                frame.fill_rectangle(
                                    Point::new(b_span.start, row_span.start),
                                    Size::new(b_span.size, row_span.size),
                                    buy_color,
                                );
                            }
                            if sell_w >= min_row_height {
                                let s_span = pixels.snapped_x_span(spine_x - sell_w, spine_x);
                                frame.fill_rectangle(
                                    Point::new(s_span.start, row_span.start),
                                    Size::new(s_span.size, row_span.size),
                                    sell_color,
                                );
                            }
                        }
                    }
                    VolumeProfileMode::DeltaOnly => {
                        if max_abs_delta > 0.0 {
                            let net_delta = pos_f - neg_f;
                            let d_w = half_w
                                * (net_delta.abs() / max_abs_delta).clamp(0.0, 1.0) as f32;
                            if d_w >= min_row_height {
                                if net_delta >= 0.0 {
                                    let d_span = pixels.snapped_x_span(spine_x, spine_x + d_w);
                                    frame.fill_rectangle(
                                        Point::new(d_span.start, row_span.start),
                                        Size::new(d_span.size, row_span.size),
                                        delta_pos_cyan,
                                    );
                                } else {
                                    let d_span = pixels.snapped_x_span(spine_x - d_w, spine_x);
                                    frame.fill_rectangle(
                                        Point::new(d_span.start, row_span.start),
                                        Size::new(d_span.size, row_span.size),
                                        delta_neg_purple,
                                    );
                                }
                            }
                        }
                    }
                }
            }

            // Vertical spine axis separating Delta & Volume
            if min_bar_y.is_finite() && max_bar_y.is_finite() && max_bar_y > min_bar_y {
                let spine_span = pixels.snapped_x_span(spine_x, spine_x + min_row_height);
                let y_span = pixels.snapped_y_span(min_bar_y, max_bar_y);
                frame.fill_rectangle(
                    Point::new(spine_span.start, y_span.start),
                    Size::new(spine_span.size, y_span.size),
                    frame_line_color,
                );
            }
        }

        // 3. Session High / Low frame lines (for Recurring profiles) & VAH / VAL lines
        if let Some(line_span) = pixels.positive_x_span(zone_left, zone_right) {
            let thin_h = min_row_height.max(1.0);
            if grow_right {
                if let (Some(first), Some(last)) =
                    (distribution.levels.first(), distribution.levels.last())
                {
                    for edge_price in [first.price, last.price] {
                        let ey = scene
                            .map_primary_plot_with_anchor_f32(edge_price.to_f32_lossy(), anchor);
                        if ey.is_finite() && ey >= plot_top && ey <= plot_bottom {
                            let ys = pixels.snapped_y_span(ey - thin_h * 0.5, ey + thin_h * 0.5);
                            frame.fill_rectangle(
                                Point::new(line_span.start, ys.start),
                                Size::new(line_span.size, ys.size),
                                frame_line_color,
                            );
                        }
                    }
                }
            }

            if let (Some((val_price, vah_price)), Some((va_top, va_bot))) = (va_prices, va_y_bounds) {
                let va_h = min_row_height.max(1.2);
                let show_labels = line_span.size >= 85.0;
                let label_x = line_span.start + 4.0;
                for (prefix, price_val, va_y) in [
                    ("VAH", vah_price.to_f32_lossy(), va_top),
                    ("VAL", val_price.to_f32_lossy(), va_bot),
                ] {
                    if va_y >= plot_top && va_y <= plot_bottom {
                        let ys = pixels.snapped_y_span(va_y - va_h * 0.5, va_y + va_h * 0.5);
                        frame.fill_rectangle(
                            Point::new(line_span.start, ys.start),
                            Size::new(line_span.size, ys.size),
                            va_line_color,
                        );
                        if show_labels {
                            draw_price_tag(
                                frame,
                                label_x,
                                va_y,
                                format_price_tag(prefix, price_val),
                                va_line_color,
                                plot.x + plot.width,
                                plot_top,
                                plot_bottom,
                            );
                        }
                    }
                }
            }
        }

        // 4. POC / NPOC horizontal line (Magenta for active/naked POC)
        let Some(poc) = distribution.poc else {
            return;
        };
        let (poc_start, poc_end, poc_color) = match poc.status {
            NPoc::Naked if colors.show_poc || colors.show_npoc => (
                line_start,
                naked_line_end,
                poc_magenta,
            ),
            NPoc::None => (
                zone_left,
                zone_right,
                poc_magenta,
            ),
            NPoc::Filled {
                at: PocFillAt::Time(at),
            } if colors.show_poc => (
                line_start,
                scene
                    .x
                    .axis
                    .unit_from_time_f32(at)
                    .map(|unit| scene.map_x_plot_f32(unit))
                    .unwrap_or(naked_line_end),
                resolve_theme_color(
                    colors.color_for(VolumeProfileColorSlot::FilledPoc),
                    palette,
                    generated_accents,
                )
                .scale_alpha((0.85 * opacity_scale).min(1.0)),
            ),
            _ => return,
        };
        if !poc_start.is_finite() || !poc_end.is_finite() {
            return;
        }

        let poc_y = scene.map_primary_plot_with_anchor_f32(poc.price.to_f32_lossy(), anchor);
        if !poc_y.is_finite() || poc_y < plot_top || poc_y > plot_bottom {
            return;
        }
        let Some(line) = pixels.positive_x_span(poc_start, poc_end) else {
            return;
        };
        let raw_line_height = min_row_height.max(1.6);
        let line_span =
            pixels.snapped_y_span(poc_y - raw_line_height * 0.5, poc_y + raw_line_height * 0.5);

        frame.fill_rectangle(
            Point::new(line.start, line_span.start),
            Size::new(line.size, line_span.size),
            poc_color,
        );
        if line.size >= 85.0 {
            let poc_prefix = match poc.status {
                NPoc::Naked => "NPOC",
                _ => "POC",
            };
            draw_price_tag(
                frame,
                line.start + 4.0,
                poc_y,
                format_price_tag(poc_prefix, poc.price.to_f32_lossy()),
                poc_color,
                plot.x + plot.width,
                plot_top,
                plot_bottom,
            );
        }
    }

    fn fill_volume_profile_overlay(
        &self,
        frame: &mut PaintInputs,
        context: LayerContext<'_>,
        state: &VolumeProfileState,
        palette: &Extended,
        generated_accents: &[iced::Color; ACCENT_COUNT],
        pixels: PixelGeometry,
    ) {
        let scene = context.scene;
        let Some(base_series) = context.coordinates.series.first() else {
            return;
        };

        let Some(earliest) = scene.x.axis.time_from_unit(scene.x.min_unit) else {
            return;
        };
        let Some(latest) = scene.x.axis.time_from_unit(scene.x.max_unit) else {
            return;
        };

        let tick_size = base_series.tick_size();
        let visible_profile = self.studies.iter().find_map(|study| {
            if !study.visible() {
                return None;
            }

            if study.volume_profile_schedule()? != VolumeProfileSchedule::VisibleRange {
                return None;
            }

            let colors = study.volume_profile_colors()?;
            let width_ratio = study.volume_profile_width_ratio()?;
            let opacity_ratio = study.volume_profile_opacity_ratio()?;
            let opacity_scale = study.volume_profile_opacity_scale()?;
            let profile = match study.source() {
                StudyDataSource::Kline => state.resolve(
                    VisibleProfileKey {
                        source: {
                            let source = self.profile_bars?;
                            (
                                source.bars.generation,
                                source.bars.revision,
                                source.retained,
                            )
                        },
                        ticker: base_series.ticker_info,
                        basis: context.coordinates.basis,
                        earliest,
                        latest,
                        tick_size,
                    },
                    || {
                        let source = self.profile_bars?;
                        let bars = source
                            .bars
                            .range(
                                earliest.max(source.retained.0),
                                latest.min(source.retained.1),
                            )
                            .collect::<Vec<_>>();
                        data::chart::kline::kline_volume_profile(&bars, earliest, latest, tick_size)
                    },
                ),
                StudyDataSource::Trades => {
                    base_series.trade_price_distribution(earliest, latest, tick_size)
                }
            };
            profile.map(|profile| (profile, colors, width_ratio, opacity_ratio, opacity_scale))
        });
        let recurring_intervals = self
            .studies
            .iter()
            .filter(|study| study.visible())
            .filter_map(|study| {
                let VolumeProfileSchedule::Recurring { interval } =
                    study.volume_profile_schedule()?
                else {
                    return None;
                };
                if !study.is_interval_available(context.coordinates.basis) {
                    return None;
                }
                Some((
                    study.source(),
                    interval,
                    study.volume_profile_colors()?,
                    study.volume_profile_width_ratio()?,
                    study.volume_profile_opacity_ratio()?,
                    study.volume_profile_opacity_scale()?,
                    tick_size,
                ))
            });
        let profiles = recurring_intervals
            .flat_map(
                |(
                    source,
                    interval,
                    colors,
                    width_ratio,
                    opacity_ratio,
                    opacity_scale,
                    tick_size,
                )| {
                    let profiles = match source {
                        StudyDataSource::Kline => self
                            .recurring_profiles
                            .get(&interval)
                            .map(|index| index.visible_profiles(earliest, latest))
                            .unwrap_or_default(),
                        StudyDataSource::Trades => base_series.recurring_trade_price_distributions(
                            interval, tick_size, earliest, latest,
                        ),
                    };
                    profiles.into_iter().map(move |profile| {
                        (profile, colors, width_ratio, opacity_ratio, opacity_scale)
                    })
                },
            )
            .collect::<Vec<_>>();
        if visible_profile.is_none() && profiles.is_empty() {
            return;
        }

        let primary_plot = *scene.primary_plot();
        let min_profile_width = pixels.logical_width_from_physical(1);
        frame.with_clip(primary_plot, |frame| {
            if let Some((profile, colors, width_ratio, opacity_ratio, opacity_scale)) =
                visible_profile.as_ref()
            {
                self.draw_profile_distribution(
                    frame,
                    scene,
                    palette,
                    generated_accents,
                    profile,
                    *colors,
                    primary_plot.x + primary_plot.width,
                    primary_plot.width * width_ratio,
                    *opacity_ratio,
                    *opacity_scale,
                    primary_plot.x,
                    primary_plot.x + primary_plot.width,
                    primary_plot.x + primary_plot.width,
                    false,
                    pixels,
                );
            }

            for (anchored_profile, colors, width_ratio, opacity_ratio, opacity_scale) in profiles {
                let Some(start_unit) = scene.x.axis.unit_from_time_f32(anchored_profile.start)
                else {
                    continue;
                };
                let Some(end_unit) = scene.x.axis.unit_from_time_f32(anchored_profile.end) else {
                    continue;
                };

                let segment_left = scene.map_x_plot_f32(start_unit);
                let segment_right = scene.map_x_plot_f32(end_unit);
                if !width_ratio.is_finite() || width_ratio <= 0.0 {
                    continue;
                }
                let segment_width = (segment_right - segment_left).abs();
                if !segment_width.is_finite() || segment_width <= 0.0 {
                    continue;
                }
                let profile_width = (segment_width * width_ratio).max(min_profile_width);

                self.draw_profile_distribution(
                    frame,
                    scene,
                    palette,
                    generated_accents,
                    &anchored_profile.distribution,
                    colors,
                    segment_left,
                    profile_width,
                    opacity_ratio,
                    opacity_scale,
                    segment_left,
                    segment_right,
                    primary_plot.x + primary_plot.width,
                    true,
                    pixels,
                );
            }
        });
    }
}