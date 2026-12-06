//! The panel's refresh at the games' own frame rate, so a game runs at exactly its speed and the
//! sound needs no correction. Only the blanking changes (the back porches): the pixel clock, and
//! with it the DSI link and the panel's power-up, stay exactly as the panel driver set them.
//!
//! The clock a panel really runs at differs from the one its mode asks for (the clock controller
//! rounds it), so each known panel carries its measured clock, from the player's page-flip report
//! (flips/s x htotal x vtotal). A panel without an entry keeps its own mode.
//!
//! The mode is chosen when the panel is switched on, before the cartridge is read, so each board's
//! panel is tuned for the games it mostly runs; other games run at that rate with the player's
//! rate control, as on any panel.

use drm::control::Mode;

/// A Nintendo DS frame: 263 lines of 355 dots, 6 cycles each at 33.513982 MHz.
pub const DS_HZ: f64 = 33_513_982.0 / (263.0 * 355.0 * 6.0);
/// A Game Boy (Color, Advance) frame: 70224 cycles of 4.194304 MHz.
pub const GB_HZ: f64 = 4_194_304.0 / 70_224.0;

struct Panel {
    /// The panel's own mode, as its driver lists it: clock (kHz), htotal, vtotal.
    mode: (u32, u16, u16),
    /// The clock it really runs at, in kHz.
    real_khz: f64,
    /// The frame rate it is tuned for.
    target_hz: f64,
}

const PANELS: [Panel; 2] = [
    // RG DS (both screens, JD9365DA-H3): asks for 60.00 Hz, flips at 59.610 (8399 flips over 140.9 s).
    Panel { mode: (42_062, 1380, 508), real_khz: 41_789.0, target_hz: DS_HZ },
    // RG353VS (ST7703): asks for 60.024 Hz and flips at 60.02 (the clock is exact); GB/GBA games.
    Panel { mode: (24_150, 762, 528), real_khz: 24_150.0, target_hz: GB_HZ },
];

/// How far the back porches may move.
const H_RANGE: i32 = 24;
const V_RANGE: i32 = 6;

/// The totals closest to `target_hz` at `real_khz`, moving htotal by at most H_RANGE and vtotal by
/// at most V_RANGE; the smallest change wins a tie.
fn best_totals(real_khz: f64, target_hz: f64, ht: u16, vt: u16) -> (u16, u16) {
    let mut best = (f64::MAX, 0, ht, vt);
    for dv in -V_RANGE..=V_RANGE {
        for dh in -H_RANGE..=H_RANGE {
            let (h, v) = (ht as i32 + dh, vt as i32 + dv);
            let err = (real_khz * 1000.0 / (h as f64 * v as f64) - target_hz).abs();
            let change = dh.abs() + dv.abs() * 4;
            if err < best.0 - 1e-9 || ((err - best.0).abs() <= 1e-9 && change < best.1) {
                best = (err, change, h as u16, v as u16);
            }
        }
    }
    (best.2, best.3)
}

/// `mode` with its blanking set for the board's game rate, and the rate it really runs at; `mode`
/// unchanged (and no rate) for a panel that is not in the table.
pub fn tune(mode: Mode) -> (Mode, Option<f64>) {
    let (ht, vt) = (mode.hsync().2, mode.vsync().2);
    let Some(p) = PANELS.iter().find(|p| p.mode == (mode.clock(), ht, vt)) else { return (mode, None) };
    let (h, v) = best_totals(p.real_khz, p.target_hz, ht, vt);
    // Never into the sync pulse: only the back porch shrinks.
    let (h, v) = (h.max(mode.hsync().1 + 1), v.max(mode.vsync().1 + 1));
    let mut raw: drm_ffi::drm_mode_modeinfo = mode.into();
    raw.htotal = h;
    raw.vtotal = v;
    let nominal = raw.clock as f64 * 1000.0 / (h as f64 * v as f64);
    raw.vrefresh = nominal.round() as u32;
    (Mode::from(raw), Some(p.real_khz * 1000.0 / (h as f64 * v as f64)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert!((DS_HZ - 59.8261).abs() < 1e-4);
        assert!((GB_HZ - 59.7275).abs() < 1e-4);
    }

    #[test]
    fn rg_ds_lands_on_the_ds_rate() {
        let (h, v) = best_totals(41_789.0, DS_HZ, 1380, 508);
        let hz = 41_789_000.0 / (h as f64 * v as f64);
        assert!((hz - DS_HZ).abs() / DS_HZ < 1e-4, "{h}x{v} = {hz}");
    }

    #[test]
    fn gb_rate_on_the_rg_ds_is_one_line_less() {
        assert_eq!(best_totals(41_789.0, GB_HZ, 1380, 508), (1380, 507));
    }

    #[test]
    fn rg353vs_lands_on_the_gb_rate() {
        let (h, v) = best_totals(24_150.0, GB_HZ, 762, 528);
        let hz = 24_150_000.0 / (h as f64 * v as f64);
        assert!((hz - GB_HZ).abs() / GB_HZ < 1e-4, "{h}x{v} = {hz}");
    }

    #[test]
    fn an_exact_panel_is_left_alone() {
        assert_eq!(best_totals(60.0 * 762.0 * 528.0 / 1000.0, 60.0, 762, 528), (762, 528));
    }
}
