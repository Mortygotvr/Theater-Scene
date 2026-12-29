// ============================================================================
// 🍽️ Food Circle — a Rhai redeem: a circle at a fixed spot on screen, its
// inner ring turning one way and its numbers and letters the other
// ============================================================================
// Theater draws it itself, from food_circle/ next to this script (no OBS
// sources to add), from the layers of Food_Circle_Layers.xcf:
//   • plate.png: the still plate (the rings, the square on top, the star)
//   • spinner.png: the inner ring, under the plate, turning about its middle
//   • letters.png: the numbers and letters (the labels on the outer ring, 01
//     with them, and the symbols between the star's points), under the
//     ring, turning the other way: the square shows the label passing under it
//
// It stays where the sliders put it (a share of the canvas, the circle's
// middle), whatever the avatar does, for the redeem's Duration (else the
// slider), then it's gone.
// ============================================================================

// @param size 0.6 0.1 1.5 Size (share of the canvas height)
// @param pos_x 0.5 0 1 Position X (share of the canvas width)
// @param pos_y 0.5 0 1 Position Y (share of the canvas height)
// @param spin_speed 30 -360 360 Spin speed (°/s, below 0 the other way; the letters turn the opposite way)
// @param shown 12 1 120 Seconds shown (when the redeem has no Duration)

const PLATE_PICTURE = "food_circle/plate.png";
const SPINNER_PICTURE = "food_circle/spinner.png";
const LETTERS_PICTURE = "food_circle/letters.png";
// Drawn in id order: the letters, the spinner, then the plate over them
const LETTERS_ID = "food_circle_0_letters";
const SPINNER_ID = "food_circle_1_spinner";
const PLATE_ID = "food_circle_2_plate";
// The plate picture's size, and the spinner's square in it (pixels)
const PLATE_W = 929.0;
const PLATE_H = 975.0;
const SPINNER_X = 108.0;
const SPINNER_Y = 154.0;
const SPINNER_SIZE = 716.0;
// The letters' square in it (its middle is the rings' centre)
const LETTERS_X = 19.0;
const LETTERS_Y = 64.49;
const LETTERS_SIZE = 890.0;
// The circle's middle in the plate picture (the spinner's middle)
const MIDDLE_X = 466.0;
const MIDDLE_Y = 512.0;

fn num(value, fallback) {
    switch type_of(value) {
        "f64" => value,
        "i64" => value.to_float(),
        "string" => { try { parse_float(value) } catch { fallback } }
        _ => fallback,
    }
}

fn hide() {
    trust::remove_picture(global::LETTERS_ID);
    trust::remove_picture(global::SPINNER_ID);
    trust::remove_picture(global::PLATE_ID);
}

fn on_redeem(params) {
    // How long: the redeem's Duration (seconds, or milliseconds over a
    // minute), else the slider. 500 is the editor's default: not set
    let duration = num(params.duration, -1.0);
    if duration == 500.0 { duration = -1.0; }
    let shown = if duration > 60.0 { duration / 1000.0 } else if duration > 0.0 { duration } else { num(params.shown, 12.0) };
    let speed = num(params.spin_speed, 30.0);

    let canvas = trust::get_canvas_size();
    let cw = canvas[0].to_float();
    let ch = canvas[1].to_float();
    let s = num(params.size, 0.6) * ch / global::PLATE_H;
    let x = num(params.pos_x, 0.5) * cw - global::MIDDLE_X * s;
    let y = num(params.pos_y, 0.5) * ch - global::MIDDLE_Y * s;
    let sx = x + global::SPINNER_X * s;
    let sy = y + global::SPINNER_Y * s;
    let size = global::SPINNER_SIZE * s;
    let lx = x + global::LETTERS_X * s;
    let ly = y + global::LETTERS_Y * s;
    let lsize = global::LETTERS_SIZE * s;

    if !trust::draw_picture(global::PLATE_ID, global::PLATE_PICTURE, x, y, global::PLATE_W * s, global::PLATE_H * s) {
        trust::log(`${global::PLATE_PICTURE} isn't found next to the script`);
        return;
    }
    trust::log(`food circle at x ${x.round()}, y ${y.round()}, ${(global::PLATE_W * s).round()} px wide; ${speed} °/s; shown ${shown} s`);

    // Turn the ring and the letters about 60 times a second, for `shown`
    // seconds of the clock
    let start = timestamp();
    while start.elapsed < shown {
        let angle = (start.elapsed * speed) % 360.0;
        trust::draw_picture(global::LETTERS_ID, global::LETTERS_PICTURE, lx, ly, lsize, lsize, -angle);
        trust::draw_picture(global::SPINNER_ID, global::SPINNER_PICTURE, sx, sy, size, size, angle);
        trust::sleep(1.0 / 60.0);
    }
    hide();
}
