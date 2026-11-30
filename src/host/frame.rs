use super::*;

impl Host {
    /// Host_ServerFrame "always pause in single player if in console or menus"
    /// (id, ironwail, vkQuake: unless `key_dest == key_game`), and in the
    /// fullscreen automap. The console that only covers a connection
    /// (`forced`) doesn't count: `key_dest` stays `key_game` for it. Local
    /// games also wait while the launch pop-up has borrowed their cvars.
    pub(super) fn hold_server(&self) -> bool {
        let away = self.menu.active() || self.con.open || self.con.chat_active || self.automap.fullscreen;
        let local = qserver::addons::all_local(&self.server.core.clients);
        (self.server.core.maxclients() == 1 && away) || (local && self.menu.setup_active())
    }

    /// Toys usable this frame: this game has add-ons, a local non-deathmatch game and
    /// no remote clients. Empty (no allocation) when add-ons are off.
    pub(super) fn allowed_toys(&self) -> Vec<qserver::addons::Toy> {
        let cv = &self.server.core.cvars;
        if !self.server.core.custom || !self.server.active() {
            return Vec::new();
        }
        let all_local = qserver::addons::all_local(&self.server.core.clients);
        if !qserver::addons::allowed(true, self.cv("deathmatch") != 0.0, all_local) {
            return Vec::new();
        }
        qserver::addons::Toy::enabled(cv).collect()
    }

    pub(super) fn view_cvars(&self) -> ViewCvars {
        let v = |n: &str| self.cv(n);
        ViewCvars {
            bob: v("cl_bob"),
            bobcycle: v("cl_bobcycle"),
            bobup: v("cl_bobup"),
            rollangle: v("cl_rollangle"),
            rollspeed: v("cl_rollspeed").max(1.0),
            kicktime: v("v_kicktime").max(0.01),
            kickroll: v("v_kickroll"),
            kickpitch: v("v_kickpitch"),
            fov: self.effective_fov(),
            gunkick: v("v_gunkick") != 0.0,
            speed_blur: v("r_speedblur") != 0.0,
            viewmodel: crate::view::weapon::Alignment::from_cvar(v("r_drawviewmodel")),
            lerp_models: v("r_lerpmodels") != 0.0,
            lerp_move: v("r_lerpmove") != 0.0,
            flash: v("v_flashscale").clamp(0.0, 1.0),
            idle: crate::view::Idle {
                scale: v("v_idlescale"),
                cycle: [v("v_ipitch_cycle"), v("v_iyaw_cycle"), v("v_iroll_cycle")],
                level: [v("v_ipitch_level"), v("v_iyaw_level"), v("v_iroll_level")],
            },
            cshift: {
                const CSHIFT_CVARS: [&str; 4] = [
                    "gl_cshiftpercent_contents",
                    "gl_cshiftpercent_damage",
                    "gl_cshiftpercent_bonus",
                    "gl_cshiftpercent_powerup",
                ];
                // V_CalcBlend: gl_cshiftpercent and QuakeSpasm's per-shift
                // percentages; gl_polyblend 0 draws no blend at all
                let all = if v("gl_polyblend") != 0.0 { v("gl_cshiftpercent") / 100.0 } else { 0.0 };
                CSHIFT_CVARS.map(|name| all * v(name) / 100.0)
            },
        }
        .reduce_motion(v("a11y_reducemotion") != 0.0)
        .third_person(self.camera().third_person())
    }

    /// cl_camera: the camera perspective for every local player.
    pub(super) fn camera(&self) -> crate::view::camera::Camera {
        if let Some((origin, angles)) = self.freecam.cam {
            return crate::view::camera::Camera::Free { origin, angles };
        }
        if self.cv("chase_active") != 0.0 {
            return crate::view::camera::Camera::Chase { back: self.cv("chase_back"), right: self.cv("chase_right"), up: self.cv("chase_up") };
        }
        crate::view::camera::Camera::from_cvar(self.cv("cl_camera"))
    }

    /// Moves a computed first-person view to the cl_camera perspective
    /// (outside intermissions).
    /// `guest`: index into `guests`, or None for player 1.
    pub(super) fn place_camera(&mut self, guest: Option<usize>, v: &mut qrender::View, ft: f32) {
        let cam = self.camera();
        let cm = self.server.level.as_ref().map(|l| l.world.worldmodel.clone());
        let (cl, view) = match guest {
            Some(k) => {
                let g = &mut self.guests[k];
                (&g.cl, &mut g.view)
            }
            None => (&self.cl, &mut self.view),
        };
        if cl.intermission != 0 && !matches!(cam, crate::view::camera::Camera::Free { .. }) {
            return;
        }
        cam.place(v, cm.as_deref(), &mut view.aim, ft);
        if guest.is_none() {
            self.freecam.last_view = (v.origin, v.angles);
        }
    }

    pub(super) fn move_speeds(&self) -> MoveSpeeds {
        let v = |n: &str| self.cv(n);
        MoveSpeeds {
            forward: v("cl_forwardspeed"),
            back: v("cl_backspeed"),
            side: v("cl_sidespeed"),
            up: v("cl_upspeed"),
            yaw: v("cl_yawspeed"),
            pitch: v("cl_pitchspeed"),
            movespeedkey: v("cl_movespeedkey"),
            anglespeedkey: v("cl_anglespeedkey"),
            maxpitch: v("cl_maxpitch"),
            minpitch: v("cl_minpitch"),
        }
    }

    /// Auto-aim is allowed only when every connected player is local.
    pub(super) fn local_autoaim_allowed(&self) -> bool {
        self.local.is_some() && !self.remote() && self.server.active()
            && !self.server.core.clients.iter().any(|c| c.active && !c.local)
    }

    /// Player 1's FOV: the zoom's, then the rifle sight's.
    pub(super) fn effective_fov(&self) -> f32 {
        self.ads.fov(self.zoom_fov(), self.cv("addon_rifle_zoom"))
    }

    /// FOV after `togglezoom` / `+zoom` smoothstep (ironwail `SCR_CalcRefdef`).
    pub(super) fn zoom_fov(&self) -> f32 {
        let base = self.cv("fov").clamp(10.0, 170.0);
        let z = self.zoom.0;
        if z <= 0.0 {
            return base;
        }
        let target = self.cv("zoom_fov").clamp(10.0, 170.0);
        let t = z * z * (3.0 - 2.0 * z);
        base + (target - base) * t
    }

    /// SCR_UpdateZoom (ironwail `gl_screen.c`).
    pub(super) fn update_zoom(&mut self, dt: f32) {
        if self.zoom.1 == 0.0 {
            return;
        }
        let s = self.cv("zoom_speed");
        let speed = if s > 0.0 { s } else { 1e6 };
        let z = self.zoom.0 + self.zoom.1 * speed * dt;
        if z >= 1.0 {
            self.zoom = (1.0, 0.0);
        } else if z <= 0.0 {
            self.zoom = (0.0, 0.0);
        } else {
            self.zoom.0 = z;
        }
    }

    /// Match the renderer's 4:3-adapted FOV for each local player's viewport.
    pub(super) fn autoaim_fov(&self, fov: f32) -> [f32; 2] {
        let (w, h) = self.r.size();
        let n = 1 + self.guests.iter().filter(|g| g.cl.signon == 4).count();
        let rect = crate::splitscreen::layout(n, w, h, self.cv("r_splitscreen_layout") != 0.0)[0];
        let aspect = rect[2].max(1) as f32 / rect[3].max(1) as f32;
        let ty = (fov.to_radians() * 0.5).tan() * 0.75;
        [(ty * aspect).atan().to_degrees() * 2.0, ty.atan().to_degrees() * 2.0]
    }

    /// Living loopback targets at the client's interpolated positions.
    pub(super) fn aim_targets(&self, cl: &qclient::ClientState) -> Vec<AimTarget> {
        let mut out = Vec::new();
        let Some(l) = &self.server.level else { return out };
        let vm = &l.vm;
        let (Some(fl), Some(hp), Some(org), Some(mn), Some(mx), Some(vel)) = (
            vm.field_ofs("flags"),
            vm.field_ofs("health"),
            vm.field_ofs("origin"),
            vm.field_ofs("mins"),
            vm.field_ofs("maxs"),
            vm.field_ofs("velocity"),
        ) else {
            return out;
        };
        let maxc = self.server.core.maxclients();
        for e in 1..vm.num_edicts() as u32 {
            if vm.is_free(e) || e as usize == cl.viewentity || vm.ent_f(e, hp) <= 0.0 {
                continue;
            }
            let flags = vm.ent_f(e, fl) as i32;
            let kind = if flags & 32 != 0 {
                TargetKind::Monster
            } else if (e as usize) <= maxc {
                TargetKind::Player
            } else {
                continue;
            };
            let origin = cl.entities.get(e as usize).filter(|c| c.model != 0).map_or(vm.ent_v(e, org), |c| c.origin);
            out.push(AimTarget { id: e, origin, mins: vm.ent_v(e, mn), maxs: vm.ent_v(e, mx), velocity: vm.ent_v(e, vel), kind });
        }
        out
    }

    /// One host frame of `dt` seconds.
    pub fn frame(&mut self, dt: f64, events: Vec<HostEvent>) {
        self.fte.profile_geometry = [0; 2];
        if let Some(p) = &mut self.prof { p.begin(); }
        self.realtime += dt;
        self.con.realtime = self.realtime;
        self.con.modern = self.cv("con_modern") != 0.0;
        self.con.poll_shell();
        self.poll_demo_jobs();
        if self.quit_after_jobs && self.demo_jobs.is_empty() {
            self.quit = true;
        }
        for e in events {
            self.handle_event(e);
        }
        self.poll_pad_gestures();
        let spawns = self.server.core.spawns;
        let now = self.realtime;
        let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.delayed).into_iter().partition(|(t, ..)| *t <= now);
        self.delayed = rest;
        for (_, c, origin) in due {
            self.cbuf.add_text_from(&c, origin);
            self.cbuf.add_text_from("\n", origin);
        }
        let waited = self.exec_cbuf();
        // (a config that waits every frame never drains: `_config_done`)
        self.config_ready |= !self.quit && self.cbuf.is_empty();
        let idle = self.cbuf.is_empty();
        self.menu.sync_setup(&mut self.server.core.cvars, self.server.core.spawns, idle);
        self.qd_cli_frame();
        self.zip_prep_frame();
        if self.startup < 2 {
            self.startup += 1;
            if self.startup == 1 {
                self.startup_video();
                self.stuff_cmds();
                // one Cbuf_Execute per frame: a `wait` holds the rest
                if !waited {
                    self.exec_cbuf();
                }
            }
            // Not over a demo the command line started (`+timedemo`): the
            // references draw it bare, and benchmarks would time the menu.
            if self.startup == 2
                && !self.server.active()
                && self.demo.is_none()
                && self.cbuf.is_empty()
                && self.delayed.is_empty()
                && self.con.pty.is_none()
            {
                self.menu.open(Screen::Main);
            }
        }
        if self.demo.is_none() && !self.remote() {
            self.server.poll_map_reload(now);
        }
        self.check_local_client();
        self.sync_key_dest();
        self.sync_language();
        self.sync_menu_ui();
        self.update_menu_fling(dt as f32);
        self.sync_menu_music();
        self.menu_nav_repeat();
        if self.menu.screen == Screen::HudEditor && self.input.gamepad_connected && self.cv("joy_enable") != 0.0 {
            let (ls, rs) = self.input.sticks();
            self.menu.hud_edit.pad_stick(ls, rs, dt as f32, &mut self.server.core.cvars);
        }
        self.automap.sync_level(&self.level.mapname, self.level.bsp.as_ref());
        let dm = self.cl.gametype == 1 || self.cv("deathmatch") != 0.0;
        if dm || self.cl.signon != 4 || self.cl.intermission != 0 {
            self.automap.close_fullscreen();
        } else {
            self.automap.track_player(self.level.bsp.as_ref(), self.player_origin());
            if self.automap.fullscreen && !self.menu.active() {
                self.automap.update_controls(dt as f32, &self.input);
            }
        }

        self.prof_mark(0);
        // input (every frame, for smooth view angles)
        let ft = dt as f32;
        let in_game = self.cl.signon == 4 && self.cl.intermission == 0;
        self.input.autoaim_allowed = self.local_autoaim_allowed() && self.demo.is_none() && self.freecam.cam.is_none() && in_game && self.cl.stats[STAT_HEALTH] > 0;
        let autofire = !dm && !self.automap.fullscreen && !self.server.core.sv.paused
            && self.input.autofire_enabled(&self.server.core.cvars);
        let needs_targets = self.input.gamepad_connected
            || (self.input.autoaim_allowed && self.cv("assist_autoaim") != 0.0)
            || self.input.touch_aim_active(&self.server.core.cvars) || autofire;
        let targets = if in_game && self.cl.stats[STAT_HEALTH] > 0 && needs_targets { self.aim_targets(&self.cl) } else { Vec::new() };
        self.input.autoaim_fov = self.autoaim_fov(self.effective_fov());
        self.input.look_scale = self.ads.look_scale(self.cv("addon_rifle_zoom"));
        self.input.autoaim_players = self.cv("deathmatch") != 0.0;
        let eye = self.cl.entities.get(self.cl.viewentity).map_or([0.0; 3], |e| {
            let mut o = e.origin;
            o[2] += self.cl.viewheight;
            o
        });
        let cm = self.server.level.as_ref().filter(|_| needs_targets).map(|l| l.world.worldmodel.clone());
        let vis = cm.as_deref().map(|cm| WorldVis::new(cm, &self.cl));
        let allowed = self.demo.is_none() && self.freecam.cam.is_none() && aim_assist_allowed(dm, self.cv("sv_aimassist") != 0.0);
        let ctx = vis.as_ref().map(|v| AimContext { eye, player_velocity: self.cl.velocity, targets: &targets, vis: v, allowed });
        let mut inp = self.input.frame(&self.server.core.cvars, self.cl.viewangles, ft, ctx.as_ref());
        if self.cv("cl_alwaysrun") != 0.0 {
            inp.speed = !inp.speed;
        }
        self.freecam_frame(&mut inp, ft);
        let flying = self.freecam.cam.is_some();
        self.pend_attack |= inp.attack;
        self.pend_attack2 |= inp.attack2;
        self.pend_reload |= inp.reload;
        self.pend_jump |= inp.jump;
        self.pend_dodge |= self.input.dodge_pressed() && !flying;
        let mut impulse = inp.impulse;
        let alive = self.cl.stats[STAT_HEALTH] > 0;
        let layout = self.input.touch_layout(&self.server.core.cvars);
        let wheel_input = self.input.touch.take_wheel(&layout).map_or(
            crate::wheel::WheelInput::Button { held: self.input.wheel_held(), aim: self.input.wheel_aim },
            crate::wheel::WheelInput::Touch,
        );
        let toys = if self.local.is_some() { self.allowed_toys() } else { Vec::new() };
        let entries = crate::wheel::inventory(&self.server.core.cvars, &toys);
        let wheel_allowed = self.input.dest == KeyDest::Game && in_game && alive && self.demo.is_none() && !flying;
        let swipe = match &wheel_input {
            crate::wheel::WheelInput::Touch(qinput::touch::WheelGesture::Released { cycle, .. })
                if wheel_allowed => *cycle,
            _ => 0,
        };
        if swipe != 0 {
            impulse = swipe;
        }
        let choice = self.wheel.update(dt as f32, wheel_input, wheel_allowed, &self.cl, &entries, self.toy.held);
        self.input.wheel_open = self.wheel.open;
        self.goggles_frame(in_game, alive);
        self.toy.update_slots(&self.server.core.cvars, &toys, (inp.weapon_slot, &mut impulse), &self.cl);
        if let Some(weapon) = choice {
            self.toy.select(weapon, &self.cl, &mut impulse);
        }
        if impulse != 0 {
            self.pend_impulse = impulse;
        }
        self.ads.update(ft, crate::addons::rifle_ads::Frame {
            held: self.toy.held == Some(qserver::addons::Toy::Rifle),
            active: wheel_allowed && self.cl.intermission == 0,
            alt: inp.attack2,
            toggle: self.cv("addon_rifle_aim") != 0.0,
            reloading: crate::addons::rifle_ads::reloading(&self.cl),
        });
        if self.demo.is_none() {
            self.ads.apply(ft, &mut self.cl.viewangles, inp.look_delta[1]);
        }
        self.guest_moves(ft);
        self.bullet_time_frame(dt, in_game && alive);
        let timescale = (self.wheel_timescale() * if self.bullet_time.active { 0.2 } else { 1.0 }) as f64;
        if self.cl.signon == 4 {
            let sp = self.move_speeds();
            self.last_cmd = self.cl.base_move(&InputState { attack: false, jump: false, impulse: 0, ..inp }, &sp, ft);
        }

        self.prof_mark(1);
        // server tic
        self.accum += dt;
        let maxfps = self.cv("host_maxfps");
        let tic = if maxfps > 0.0 && maxfps <= 72.0 { 0.0 } else { SERVER_TIC };
        // Host_Frame runs Host_ServerFrame in the same frame whose commands
        // ran `map` (wait-counting scripts and the parity sweeps rely on it)
        let spawned = self.server.core.spawns != spawns && self.server.active();
        if spawned {
            self.accum = self.accum.max(tic);
            self.pend_attack = false;
            self.pend_attack2 = false;
            self.pend_reload = false;
            self.pend_jump = false;
            self.pend_dodge = false;
            self.pend_impulse = 0;
        }
        if self.accum >= tic {
            let mut sdt = self.accum.min(0.1) * timescale;
            // Host_AdvanceTime: host_timescale scales the frame, else
            // host_framerate fixes it (slow motion, deterministic tests).
            let (hts, hfr) = (self.cv("host_timescale") as f64, self.cv("host_framerate") as f64);
            if hts > 0.0 {
                sdt *= hts;
            } else if hfr > 0.0 {
                sdt = hfr;
            }
            self.accum = 0.0;
            if let Some(i) = self.local && !spawned {
                let mut cmd = self.last_cmd;
                let auto_attack = autofire && !self.pend_attack && self.pend_impulse == 0 && self.toy.held.is_none()
                    && aim_vis::autofire_target(ctx.as_ref(), &self.cl);
                cmd.buttons = self.toy.buttons(self.pend_attack || auto_attack, self.ads.alt(self.toy.held, self.pend_attack2), self.pend_reload, self.pend_jump)
                    | if self.pend_dodge { qserver::addons::BUTTON_DODGE } else { 0 };
                cmd.impulse = self.pend_impulse;
                // The server acks the lossless local client's frames itself;
                // only full-resend requests (-1) go back.
                for a in self.cl.ack_frames.drain(..) {
                    if a == -1 {
                        self.server.ack_frame(i, -1);
                    }
                }
                if self.cl.build_move(&cmd).is_some() {
                    self.server.set_move(i, ClientMove {
                        angles: cmd.viewangles,
                        forward: cmd.forwardmove,
                        side: cmd.sidemove,
                        up: cmd.upmove,
                        buttons: cmd.buttons,
                        impulse: cmd.impulse,
                    });
                    self.pend_attack = false;
                    self.pend_attack2 = false;
                    self.pend_reload = false;
                    self.pend_jump = false;
                    self.pend_dodge = false;
                    self.pend_impulse = 0;
                }
            }
            for g in &mut self.guests {
                g.send(&mut self.server);
            }
            if let Some(q) = &mut self.qw_client {
                let c = self.last_cmd;
                let cmd = qnet::qw::UserCmd {
                    msec: 0,
                    angles: c.viewangles,
                    forwardmove: c.forwardmove.clamp(-32768.0, 32767.0) as i16,
                    sidemove: c.sidemove.clamp(-32768.0, 32767.0) as i16,
                    upmove: c.upmove.clamp(-32768.0, 32767.0) as i16,
                    buttons: self.pend_attack as u8 | (self.pend_jump as u8) << 1,
                    impulse: self.pend_impulse,
                };
                let active = self.cl.signon == 4;
                q.recording_qwd = self.recording.as_ref().is_some_and(|w| w.is_qwd());
                q.send_cmd(cmd, self.realtime);
                let tape = q.take_qwd_tape();
                if !tape.is_empty()
                    && let Some(w) = &mut self.recording
                    && w.is_qwd()
                    && let Err(e) = w.write_raw(&tape)
                {
                    self.con.print(&format!("demo write failed: {e}\n"));
                    self.recording = None;
                }
                if active {
                    self.pend_attack = false;
                    self.pend_jump = false;
                    self.pend_dodge = false;
                    self.pend_impulse = 0;
                }
            }
            if self.net_client.is_some() && self.local.is_none() {
                let mut cmd = self.last_cmd;
                cmd.buttons = self.pend_attack as u16 | (self.pend_jump as u16) << 1;
                cmd.impulse = self.pend_impulse;
                if let Some(m) = self.cl.build_move_dt(&cmd, sdt as f32)
                    && let Some(n) = &mut self.net_client
                {
                    n.send_unreliable(&m, self.realtime);
                    self.pend_attack = false;
                    self.pend_jump = false;
                    self.pend_dodge = false;
                    self.pend_impulse = 0;
                }
            }
            self.forward_client_cmds();
            if let Some(n) = &mut self.net_server {
                let host = self.server.core.cvars.by_name("hostname").map_or(String::new(), |c| c.string.clone());
                n.receive(&mut self.server, self.realtime, &host);
            }
            // Keep QC localcmd text for the shared host Cbuf (see exec_cbuf).
            let t = self.server.take_text();
            self.cbuf.add_text(&t);
            let hold = self.hold_server() || self.hitstop_hold();
            self.server.frame_held(sdt, hold);
            if self.server.error().is_some() {
                // Host_Error: the server printed it; shut down and disconnect
                self.drain_server_log();
                self.demonum = -1;
                self.stop_game();
                self.server.take_error();
            }
            if !hold && !self.server.core.sv.paused {
                self.sample_strafe_hud();
            }
            if let Some(n) = &mut self.net_server {
                n.send(&mut self.server, self.realtime);
            }
            self.drain_server_log();
            self.feed_client();
            for g in &mut self.guests {
                g.feed(&mut self.server);
            }
            self.guest_sounds();
            self.guest_center_prints();
        }
        self.prof_mark(2);
        self.poll_remote();
        self.poll_qw();
        self.poll_server_searches();
        self.update_pings();
        self.read_demo(dt);
        self.check_local_client();
        self.sync_fte();
        let nolerp = self.cv("cl_nolerp") != 0.0;
        self.cl.cl_nolerp = nolerp;
        for g in &mut self.guests {
            g.cl.cl_nolerp = nolerp;
        }
        if self.cl.signon > 0 {
            // Demos run at their playback speed (rewinding seeks instead).
            let cdt = if self.demo.is_some() { dt * f64::from(self.demo_speed()).max(0.0) } else { dt * timescale };
            self.cl.frame(cdt);
            self.apply_nq_prediction();
            self.apply_qw_prediction();
        }
        for g in &mut self.guests {
            if g.cl.signon > 0 {
                g.cl.frame(dt * timescale);
            }
        }
        self.process_client_events();
        self.guest_feedback();
        self.track_rumble();
        self.update_death();
        self.sync_key_dest();
        self.update_autosave();
        self.update_zoom(ft);
        self.con.update(ft);

        self.prof_mark(3);
        let (view, gun) = if self.cl.signon == 4 && !self.level.mapname.is_empty() {
            let mut cv = self.view_cvars();
            if self.toy.held.is_some() { cv.viewmodel = crate::view::weapon::Alignment::Hidden; }
            let (mut v, g) = self.view.calc_refdef(&mut self.cl, &cv, &self.level, ft);
            self.place_camera(None, &mut v, ft);
            let reserve = self.hud_reserve();
            if reserve > 0.0 && self.cl.intermission == 0 {
                let (_, h) = self.r.size();
                v.reserve_bottom = (reserve * crate::draw::Canvas::new(1, h).scale) as u32;
            }
            (Some(v), g)
        } else {
            (None, None)
        };
        self.frame_brushes = None;
        self.update_sound(view.as_ref(), ft);
        self.update_export();
        self.prof_mark(4);
        let capture = self.wants_capture();
        let exporting = self.exporting();
        if capture {
            self.r.request_capture();
        }
        // export frames go offscreen; the window shows the export screen
        if exporting {
            self.r.present_next(false);
        }
        if !self.dedicated {
            self.render(view, gun, ft);
        }
        if capture {
            self.write_captures();
        }
        if exporting && self.exporting() {
            let p = self.export_progress();
            self.render_export_ui(p, false);
        }
        if let Some(p) = &mut self.prof {
            p.mark(5);
            p.end(self.r.fence_wait_ns(), [
                self.fte.sys.num_particles(), self.fte.sys.num_beams(), self.fte.sys.num_decals(),
                self.fte.profile_geometry[0], self.fte.profile_geometry[1],
            ]);
        }
    }

    fn prof_mark(&mut self, k: usize) {
        if let Some(p) = &mut self.prof { p.mark(k); }
    }

    pub(super) fn update_sound(&mut self, view: Option<&qrender::View>, ft: f32) {
        self.last_audio_view = view.cloned();
        let vol = (self.cv("volume"), self.cv("bgmvolume"));
        if self.snd.is_none() {
            return;
        }
        let mut l = Listener { view_entity: self.cl.viewentity as i32, frametime: ft, ..Default::default() };
        (l.ambient_level, l.ambient_fade) = (self.cv("ambient_level"), self.cv("ambient_fade"));
        if let Some(v) = view {
            l.origin = v.origin;
            let (f, r, u) = angle_vectors(Vec3::from_array(v.angles));
            l.forward = f.to_array();
            l.right = r.to_array();
            l.up = u.to_array();
            if let Some(bsp) = &self.level.bsp {
                let leaf = bsp_leaf(bsp, v.origin);
                l.ambient_levels = bsp.leafs.get(leaf).map(|lf| lf.ambient_level);
            }
            l.underwater = self.cl.force_underwater || self.contents(v.origin) <= crate::view::CONTENTS_WATER;
        }
        // Split-screen: every other local player is a listener too.
        for g in self.guests.iter().filter(|g| g.cl.signon == 4).take(qsound::MAX_OTHER_LISTENERS) {
            let Some(e) = g.cl.entities.get(g.cl.viewentity) else { continue };
            let ear = [e.origin[0], e.origin[1], e.origin[2] + g.cl.viewheight];
            l.others[l.num_others] = (ear, g.cl.viewentity as i32);
            l.num_others += 1;
        }
        let paused = self.cl.paused || self.demo_seeking || self.menu.active();
        let Some(snd) = &mut self.snd else { return };
        if vol != self.last_vol {
            snd.set_volume(vol.0);
            snd.set_bgm_volume(vol.1);
            self.last_vol = vol;
        }
        self.audio_fx.frame(
            &self.server.core.cvars,
            &self.server.core.fs,
            &self.cl,
            &self.guests,
            &self.level,
            &mut self.frame_brushes,
            view,
            l.underwater,
            self.realtime,
            paused,
            snd,
        );
        snd.update(l);
    }

    pub(super) fn contents(&self, p: [f32; 3]) -> i32 {
        if let Some(l) = &self.server.level {
            return l.world.point_contents(Vec3::from_array(p));
        }
        // Demo playback has no server world: use the client's BSP leaves.
        self.level.bsp.as_ref().and_then(|b| b.leafs.get(bsp_leaf(b, p))).map_or(-1, |l| l.contents)
    }
}
