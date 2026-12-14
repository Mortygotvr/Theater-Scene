// ============================================================================
// 🌌 Doom — Custom Rhai Script Redeem (Gravitational Void Singularity)
// ============================================================================
// The Rhai twin of doom.lua (same sliders, same motion):
//   1. Target Swirl Vortex: the GPU Swirl shader (filters/swirl.lua) on the
//      target avatar/source, an inward-twisting black hole.
//   2. Multi-Source Gravitational Pull: every other visible source is pulled
//      toward the target in a floating orbital spiral...
//   3. ...shrinking from 100% to 0% and spinning with gravitational torque,
//      until it vanishes into the singularity.
//   4. The singularity holds, then every source blossoms back to its last pose.
//   5. Tumbling: each pulled source also pitches and yaws at one constant
//      speed, in its own random direction.
// ============================================================================

// Sliders in the Studio's redeem editor (// @param name default min max label):
// @param swirl_intensity 8 0 20 Swirl strength
// @param swirl_radius 0.85 0.1 1.5 Swirl size
// @param swirl_speed 2.5 0 10 Swirl spin speed
// @param tumble_speed 180 0 720 Tumble speed (°/s)

// A number from a param (a number, or text holding one), else `fallback`
fn num(value, fallback) {
    switch type_of(value) {
        "f64" => value,
        "i64" => value.to_float(),
        "string" => {
            try { parse_float(value) } catch { fallback }
        }
        _ => fallback,
    }
}

fn clamp(x, lo, hi) {
    if x < lo { lo } else if x > hi { hi } else { x }
}

fn on_redeem(params) {
    // 1. Target name and duration
    let target = params.target ?? "";
    let speed_ratio = clamp(num(params.speed, 4.5) / 4.5, 0.2, 10.0);

    // Duration: seconds, or milliseconds when over a minute (500: the default, 5 s)
    let raw_dur = num(params.duration, -1.0);
    let doom_duration = if raw_dur < 0.0 || raw_dur == 500.0 { 5.0 } else if raw_dur > 60.0 { raw_dur / 1000.0 } else { raw_dur };
    doom_duration = clamp(doom_duration, 0.8, 60.0);

    // 2. Where the target is
    let canvas = trust::get_canvas_size();
    let target_info = trust::get_target_info(target);
    let target_name = target_info.name ?? target;
    let target_cx = target_info.center_x ?? 0.0;
    let target_cy = target_info.center_y ?? 0.0;
    if target_cx <= 0.0 { target_cx = canvas[0].to_float() * 0.5; }
    if target_cy <= 0.0 { target_cy = canvas[1].to_float() * 0.5; }

    // 3. The swirl on the target (relative to the theater-scene folder)
    trust::trigger_reaction(#{
        target: target_name,
        impactReactions: #{
            custom_script: #{
                enabled: true,
                path: "filters/swirl.lua",
                duration_ms: (doom_duration * 1000.0).floor().to_int(),
                params: #{
                    swirl_radius: num(params.swirl_radius, 0.85),
                    swirl_intensity: num(params.swirl_intensity, 8.0),
                    swirl_speed: num(params.swirl_speed, 2.5) * speed_ratio,
                },
            },
        },
    });

    // Optional launch sound
    let sound = params.sound ?? "";
    if type_of(sound) == "string" && sound != "" {
        trust::play_sound(sound);
    }

    // 4. Every other visible source is a victim
    let tumble_speed = num(params.tumble_speed, 180.0);
    let victims = [];
    for s in trust::get_sources() {
        let name = s.name;
        let is_target_source = name == target_name
            || (target != "" && name.to_lower() == target.to_lower())
            || name.to_lower() == target_name.to_lower();
        let is_overlay = name.contains("Throwables Layer") || name.contains("Native Chat");

        if !is_target_source && !is_overlay && s.is_visible {
            let sw = if s.width > 0.0 { s.width } else { 200.0 };
            let sh = if s.height > 0.0 { s.height } else { 200.0 };
            let dx = s.x + sw * 0.5 - target_cx;
            let dy = s.y + sh * 0.5 - target_cy;
            let dist = (dx * dx + dy * dy).sqrt();
            // Tumble direction: the same speed for all, a random direction
            // each (how much of it goes to pitch and how much to yaw)
            let tumble_dir = trust::random() * 2.0 * PI();
            victims.push(#{
                tumble_pitch: tumble_dir.cos() * tumble_speed,
                tumble_yaw: tumble_dir.sin() * tumble_speed,
                name: name,
                orig_x: s.x,
                orig_y: s.y,
                orig_w: sw,
                orig_h: sh,
                orig_roll: s.roll,
                orig_pitch: s.pitch ?? 0.0,
                orig_yaw: s.yaw ?? 0.0,
                orig_visible: s.is_visible,
                initial_dist: if dist > 10.0 { dist } else { 10.0 },
                initial_angle: atan(dy, dx),
            });
        }
    }

    // 5. The spiral pull, shrinking (faster with speed), then the hold
    let pull_duration = doom_duration * 0.9;
    let pull_alt = (doom_duration * 0.85) / speed_ratio.sqrt();
    if pull_alt < 0.5 { pull_alt = 0.5; }
    if pull_alt < pull_duration { pull_duration = pull_alt; }
    let dt = 0.02;
    let total_steps = (pull_duration / dt).floor().to_int();
    if total_steps < 1 { total_steps = 1; }

    for step in 1..=total_steps {
        let progress = step.to_float() / total_steps.to_float();
        let grav_progress = progress ** 1.6;
        let elapsed = step.to_float() * dt;
        let i = 0;
        for vic in victims {
            i += 1;
            // Inward spiral radius collapsing to 0
            let radius = vic.initial_dist * (1.0 - grav_progress);
            if radius < 0.0 { radius = 0.0; }
            // Orbit around the singularity
            let orbit_speed = (6.0 + i.to_float() * 1.2) * speed_ratio;
            let angle = vic.initial_angle + (progress ** 1.8) * orbit_speed;
            // Shrinking (1 to 0)
            let scale = (1.0 - grav_progress) ** 1.2;
            if scale < 0.001 { scale = 0.001; }
            let w = vic.orig_w * scale;
            let h = vic.orig_h * scale;
            // Centre on the orbit
            let cx = target_cx + radius * angle.cos();
            let cy = target_cy + radius * angle.sin();

            trust::set_source_transform(vic.name, #{
                x: cx - w * 0.5,
                y: cy - h * 0.5,
                width: w,
                height: h,
                // Tidal spin, and the tumble at a constant speed (°/s)
                roll: vic.orig_roll + (progress ** 1.8) * (540.0 + i.to_float() * 90.0) * speed_ratio,
                pitch: vic.orig_pitch + vic.tumble_pitch * elapsed,
                yaw: vic.orig_yaw + vic.tumble_yaw * elapsed,
                // Gone into the target once swallowed
                is_visible: progress < 0.94 && radius > 12.0 && scale > 0.03,
            });
        }
        trust::sleep(dt);
    }

    // Every victim hidden at the end of the pull
    for vic in victims {
        trust::set_source_transform(vic.name, #{ x: target_cx, y: target_cy, width: 0.0, height: 0.0, is_visible: false });
    }

    // 6. The singularity holds (the sources stay swallowed)
    let hold_time = doom_duration - pull_duration;
    trust::sleep(if hold_time > 0.4 { hold_time } else { 0.4 });

    // 7. Every victim blossoms back to its last pose
    let restore_steps = (15.0 / speed_ratio.sqrt()).floor().to_int();
    if restore_steps < 5 { restore_steps = 5; }
    for step in 1..=restore_steps {
        let p = step.to_float() / restore_steps.to_float();
        let ease = (p * PI() * 0.5).sin();
        for vic in victims {
            let w = vic.orig_w * ease;
            let h = vic.orig_h * ease;
            trust::set_source_transform(vic.name, #{
                x: target_cx + (vic.orig_x - target_cx) * ease,
                y: target_cy + (vic.orig_y - target_cy) * ease,
                width: if w > 1.0 { w } else { 1.0 },
                height: if h > 1.0 { h } else { 1.0 },
                roll: vic.orig_roll * ease,
                pitch: vic.orig_pitch * ease,
                yaw: vic.orig_yaw * ease,
                is_visible: p > 0.05 && vic.orig_visible,
            });
        }
        trust::sleep(0.02);
    }

    // Exactly the pose captured
    for vic in victims {
        trust::set_source_transform(vic.name, #{
            x: vic.orig_x,
            y: vic.orig_y,
            width: vic.orig_w,
            height: vic.orig_h,
            roll: vic.orig_roll,
            pitch: vic.orig_pitch,
            yaw: vic.orig_yaw,
            is_visible: vic.orig_visible,
        });
    }

    // Every source back to its last pose sent
    trust::reset_sources();
}
