use crate::chart::Basis;
use crate::config::theme::{ThemeColor, ThemeColorRole, ThemeColorShade};
use exchange::{
    SizeUnit, TickerInfo, Trade, UnixMs,
    unit::{Price, qty::volume_size_unit},
};
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};

pub const DEFAULT_BIG_TRADES_THRESHOLD: u64 = 250_000;
pub const MIN_BIG_TRADES_THRESHOLD: u64 = 10_000;
pub const MAX_BIG_TRADES_THRESHOLD: u64 = 25_000_000;
pub const DEFAULT_SWEEP_WINDOW_MS: u64 = 150;
pub const AUTO_FILTER_CAPTURE_FLOOR: u64 = 50_000;
const BIG_TRADES_MANTISSAS: [u64; 9] = [10, 15, 20, 25, 30, 40, 50, 60, 75];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BigTradesAutoFilter {
    #[default]
    Off,
    Low,
    Medium,
    High,
}

impl BigTradesAutoFilter {
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    pub const fn quantile(self) -> Option<f64> {
        match self {
            Self::Off => None,
            Self::Low => Some(0.75),
            Self::Medium => Some(0.88),
            Self::High => Some(0.95),
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Manual",
            Self::Low => "Auto: Low",
            Self::Medium => "Auto: Med",
            Self::High => "Auto: High",
        }
    }
}

impl Display for BigTradesAutoFilter {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => write!(f, "Manual"),
            Self::Low => write!(f, "Auto (Low / Sensitive)"),
            Self::Medium => write!(f, "Auto (Medium / Balanced)"),
            Self::High => write!(f, "Auto (High / Whales Only)"),
        }
    }
}

const fn big_trades_nice_threshold(step: usize) -> u64 {
    let mut scale = MIN_BIG_TRADES_THRESHOLD / BIG_TRADES_MANTISSAS[0];
    let mut decade = step / BIG_TRADES_MANTISSAS.len();
    while decade > 0 {
        scale *= 10;
        decade -= 1;
    }
    BIG_TRADES_MANTISSAS[step % BIG_TRADES_MANTISSAS.len()] * scale
}

pub const fn big_trades_step_count() -> usize {
    let mut count = 0;
    while big_trades_nice_threshold(count) <= MAX_BIG_TRADES_THRESHOLD {
        count += 1;
    }
    count
}

const BIG_TRADES_THRESHOLDS: [u64; big_trades_step_count()] = {
    let mut thresholds = [0_u64; big_trades_step_count()];
    let mut step = 0;
    while step < thresholds.len() {
        thresholds[step] = big_trades_nice_threshold(step);
        step += 1;
    }
    thresholds
};

pub(super) fn default_big_trades_threshold() -> u64 {
    DEFAULT_BIG_TRADES_THRESHOLD
}

pub(super) const fn default_big_trades_radius_scale() -> Option<i32> {
    Some(100)
}

pub(super) const fn default_big_trades_buy_color() -> ThemeColor {
    ThemeColor::new(ThemeColorRole::Success, ThemeColorShade::Soft)
}

pub(super) const fn default_big_trades_sell_color() -> ThemeColor {
    ThemeColor::new(ThemeColorRole::Danger, ThemeColorShade::Soft)
}

pub fn big_trades_threshold_at_step(step: usize) -> u64 {
    BIG_TRADES_THRESHOLDS[step.min(BIG_TRADES_THRESHOLDS.len() - 1)]
}

pub fn big_trades_step_for_threshold(threshold: u64) -> usize {
    let threshold = threshold.clamp(MIN_BIG_TRADES_THRESHOLD, MAX_BIG_TRADES_THRESHOLD);
    let target = (threshold as f64).ln();
    BIG_TRADES_THRESHOLDS
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| {
            distance_in_log_space(**left, target).total_cmp(&distance_in_log_space(**right, target))
        })
        .map(|(index, _)| index)
        .unwrap_or_default()
}

fn distance_in_log_space(candidate: u64, target: f64) -> f64 {
    ((candidate as f64).ln() - target).abs()
}

pub fn big_trades_threshold_label(threshold: u64) -> String {
    format!(">${}", crate::util::abbr_large_numbers(threshold as f64))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BigTradesConfig {
    pub threshold: u64,
    pub auto_filter: BigTradesAutoFilter,
    pub radius_scale: Option<i32>,
    pub buy_color: ThemeColor,
    pub sell_color: ThemeColor,
}

impl BigTradesConfig {
    pub const fn effective_cache_threshold(self) -> u64 {
        match self.auto_filter {
            BigTradesAutoFilter::Off => self.threshold,
            BigTradesAutoFilter::Low
            | BigTradesAutoFilter::Medium
            | BigTradesAutoFilter::High => AUTO_FILTER_CAPTURE_FLOOR,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BigTradeEntry {
    pub index: usize,
    pub time: UnixMs,
    pub price: Price,
    pub notional: f64,
    pub is_sell: bool,
    pub print_count: u32,
    pub max_single_notional: f64,
}

#[derive(Debug, Clone, Copy)]
struct PendingSweep {
    start_index: usize,
    start_time: UnixMs,
    last_time: UnixMs,
    anchor_price: Price,
    notional: f64,
    max_single_notional: f64,
    print_count: u32,
    is_sell: bool,
    emitted_idx: Option<usize>,
}

pub(crate) struct BigTradesCache {
    threshold: u64,
    sweep_window_ms: u64,
    entries: Vec<BigTradeEntry>,
    pending: Option<PendingSweep>,
    consumed: usize,
}

impl BigTradesCache {
    pub(crate) fn new_empty(threshold: u64) -> Self {
        Self {
            threshold,
            sweep_window_ms: DEFAULT_SWEEP_WINDOW_MS,
            entries: Vec::new(),
            pending: None,
            consumed: 0,
        }
    }

    pub(crate) fn threshold(&self) -> u64 {
        self.threshold
    }

    pub(crate) fn in_time_range(&self, start: UnixMs, end: UnixMs) -> &[BigTradeEntry] {
        let lo = self.entries.partition_point(|entry| entry.time < start);
        let hi = self.entries.partition_point(|entry| entry.time <= end);
        &self.entries[lo..hi]
    }

    pub(crate) fn in_index_range(&self, lo: usize, hi: usize) -> &[BigTradeEntry] {
        let start = self.entries.partition_point(|entry| entry.index < lo);
        let end = self.entries.partition_point(|entry| entry.index < hi);
        &self.entries[start..end]
    }

    pub(crate) fn append(&mut self, trades: &[Trade], ticker_info: &TickerInfo, basis: Basis) {
        let start = self.consumed;
        let previous_len = self.entries.len();
        let size_in_quote_ccy = volume_size_unit() == SizeUnit::Quote;
        let market_type = ticker_info.market_type();
        let threshold = self.threshold as f64;
        let window_ms = self.sweep_window_ms;

        for (offset, trade) in trades.iter().enumerate() {
            let notional =
                market_type.qty_in_quote_value(trade.qty, trade.price, size_in_quote_ccy);
            if notional <= 0.0 || !notional.is_finite() {
                continue;
            }
            let trade_index = start + offset;

            let can_merge = self.pending.is_some_and(|p| {
                window_ms > 0
                    && p.is_sell == trade.is_sell
                    && trade.time >= p.last_time
                    && trade.time.saturating_sub(window_ms) <= p.start_time
            });

            if can_merge {
                if let Some(p) = self.pending.as_mut() {
                    p.last_time = trade.time;
                    p.notional += notional;
                    p.print_count = p.print_count.saturating_add(1);
                    if notional >= p.max_single_notional {
                        p.max_single_notional = notional;
                        p.anchor_price = trade.price;
                    }
                    if p.notional >= threshold {
                        let updated = BigTradeEntry {
                            index: p.start_index,
                            time: p.start_time,
                            price: p.anchor_price,
                            notional: p.notional,
                            is_sell: p.is_sell,
                            print_count: p.print_count,
                            max_single_notional: p.max_single_notional,
                        };
                        if let Some(slot) = p.emitted_idx.and_then(|idx| self.entries.get_mut(idx)) {
                            *slot = updated;
                        } else {
                            let idx = self.entries.len();
                            self.entries.push(updated);
                            p.emitted_idx = Some(idx);
                        }
                    }
                }
            } else {
                let mut p = PendingSweep {
                    start_index: trade_index,
                    start_time: trade.time,
                    last_time: trade.time,
                    anchor_price: trade.price,
                    notional,
                    max_single_notional: notional,
                    print_count: 1,
                    is_sell: trade.is_sell,
                    emitted_idx: None,
                };
                if p.notional >= threshold {
                    let idx = self.entries.len();
                    self.entries.push(BigTradeEntry {
                        index: p.start_index,
                        time: p.start_time,
                        price: p.anchor_price,
                        notional: p.notional,
                        is_sell: p.is_sell,
                        print_count: p.print_count,
                        max_single_notional: p.max_single_notional,
                    });
                    p.emitted_idx = Some(idx);
                }
                self.pending = Some(p);
            }
        }

        if basis.is_time()
            && !self.entries[previous_len.saturating_sub(1)..]
                .is_sorted_by_key(|entry| (entry.time, entry.index))
        {
            self.entries
                .sort_unstable_by_key(|entry| (entry.time, entry.index));
            self.pending = None;
        }
        self.consumed += trades.len();
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.pending = None;
        self.consumed = 0;
    }
}