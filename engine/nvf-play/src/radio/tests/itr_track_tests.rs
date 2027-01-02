use super::*;

const TRACK_HANDLER: &str = r#"SetEventHandler "ITR:OnRadioTrackChange" (Begin Function {string_var file, int injected}
PrintC "%z|%g" file injected
End)"#;

#[test]
fn itr_radio_track_reports_decoded_pipboy_tracks_and_resets_after_load() {
    let mut sim = crate::sim::test_world::sim(vec![], vec![]);
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    rt.game.run_source(TRACK_HANDLER, Default::default()).unwrap();

    let station = (FormId(0x801), 0x800);
    let mut playing = HashMap::from([(PIPBOY, playing_line(station.1, 0.5))]);
    let mut want = Want {
        key: PIPBOY, station: station.1, track: Track::Line { info: FormId(1), part: 0 },
        path: "radio/a.wav".into(), level: 0.5, into: 0.0, response: Some((FormId(1), 0, false)),
        at: None,
    };
    let step = |rt: &mut crate::script::Runtime, sim: &mut SimState, tuned, want: &Want, playing: &HashMap<_, _>| {
        let track = active_radio_track(&rt.game, tuned, |_| None, std::slice::from_ref(want), playing, 1.0, true);
        with_world(rt, sim, |rt| rt.game.report_itr_radio_track(track));
    };
    step(rt, &mut sim, None, &want, &playing);
    assert!(rt.game.console_out.is_empty());
    step(rt, &mut sim, Some(station), &want, &playing);
    step(rt, &mut sim, Some(station), &want, &playing);
    assert_eq!(rt.game.console_out, ["radio/a.wav|0"]);

    want.track = Track::Line { info: FormId(2), part: 0 };
    want.response = Some((FormId(2), 0, false));
    want.path = "radio/b.wav".into();
    let played = playing.get_mut(&PIPBOY).unwrap();
    played.track = want.track.clone();
    played.file.clone_from(&want.path);
    step(rt, &mut sim, Some(station), &want, &playing);
    step(rt, &mut sim, None, &want, &playing);
    step(rt, &mut sim, None, &want, &playing);
    step(rt, &mut sim, Some(station), &want, &playing);
    assert_eq!(&rt.game.console_out[1..], ["radio/b.wav|0", "|0", "radio/b.wav|0"]);

    let ordinary_track = want.track.clone();
    let ordinary_response = want.response.take();
    want.track = Track::Loop(want.path.clone());
    let played = playing.get_mut(&PIPBOY).unwrap();
    played.track = want.track.clone();
    played.injected = true;
    step(rt, &mut sim, Some(station), &want, &playing);
    step(rt, &mut sim, Some(station), &want, &playing);
    assert_eq!(&rt.game.console_out[4..], ["radio/b.wav|1"]);

    want.track = ordinary_track;
    want.response = ordinary_response;
    let played = playing.get_mut(&PIPBOY).unwrap();
    played.track = want.track.clone();
    played.injected = false;

    let mut ambient = Want {
        key: 0x900, station: 0x820, track: want.track.clone(), path: "radio/ambient.wav".into(),
        level: 0.5, into: 0.0, response: want.response, at: Some([0.0; 3]),
    };
    let mut receiver = playing_line(ambient.station, 0.5);
    receiver.track = ambient.track.clone();
    receiver.file.clone_from(&ambient.path);
    playing.insert(ambient.key, receiver);
    let of_station = ambient.station;
    let speaker = |b| (b == of_station).then_some(0x821);
    assert_eq!(active_radio_track(&rt.game, None, speaker, std::slice::from_ref(&ambient), &playing, 1.0, true), Some((FormId(0x821), FormId(2), "radio/ambient.wav", false)));
    ambient.level = 0.0;
    assert_eq!(active_radio_track(&rt.game, None, speaker, &[ambient], &playing, 1.0, true), None);

    let save = with_world(rt, &mut sim, |rt| rt.game.snapshot());
    rt.restore_save(&mut sim, save).unwrap();
    // Lambda handlers belong to the old game, so register a fresh listener.
    rt.game.run_source(TRACK_HANDLER, Default::default()).unwrap();
    step(rt, &mut sim, Some(station), &want, &playing);
    assert_eq!(rt.game.console_out, ["radio/b.wav|0"]);
}

#[test]
fn itr_radio_track_skips_muted_world_and_table_receivers() {
    let mut sim = crate::sim::test_world::sim(vec![], vec![]);
    for (key, at) in [(0x900, Some([0.0; 3])), (TABLE, None)] {
        let mut script = ScriptState::over_no_plugins();
        let rt = script.rt.as_mut().unwrap();
        rt.game.run_source(TRACK_HANDLER, Default::default()).unwrap();

        let station = 0x800;
        let receiver = playing_line(station, 0.5);
        let want = Want {
            key, station, track: receiver.track.clone(), path: receiver.file.clone(),
            level: 0.5, into: 0.0, response: Some((FormId(1), 0, false)), at,
        };
        let playing = HashMap::from([(key, receiver)]);
        let speaker = |b| (b == station).then_some(0x801);
        let step = |rt: &mut crate::script::Runtime, sim: &mut SimState, volume| {
            let track = active_radio_track(&rt.game, None, speaker, std::slice::from_ref(&want), &playing, volume, true);
            with_world(rt, sim, |rt| rt.game.report_itr_radio_track(track));
        };

        step(rt, &mut sim, 0.0);
        assert!(rt.game.console_out.is_empty(), "receiver {key:#x}");
        step(rt, &mut sim, 0.5);
        assert_eq!(rt.game.console_out, ["radio/a.wav|0"], "receiver {key:#x}");
        step(rt, &mut sim, 0.0);
        step(rt, &mut sim, 0.0);
        assert_eq!(rt.game.console_out, ["radio/a.wav|0", "|0"], "receiver {key:#x}");
    }
}

/// Play Music off: a song is not the audible programme, talk still is (#8455).
#[test]
fn itr_radio_track_skips_songs_with_play_music_off() {
    let script = ScriptState::over_no_plugins();
    let rt = script.rt.as_ref().unwrap();
    let station = 0x800;
    let speaker = |b| (b == station).then_some(0x801);
    for song in [true, false] {
        let mut receiver = playing_line(station, 0.5);
        receiver.song = song;
        let want = Want {
            key: 0x900, station, track: receiver.track.clone(), path: receiver.file.clone(),
            level: 0.5, into: 0.0, response: Some((FormId(1), 0, song)), at: Some([0.0; 3]),
        };
        let playing = HashMap::from([(0x900, receiver)]);
        let track = |music_on| active_radio_track(&rt.game, None, speaker, std::slice::from_ref(&want), &playing, 1.0, music_on).is_some();
        assert!(track(true), "Play Music on, song {song}");
        assert_eq!(track(false), !song, "Play Music off, song {song}");
    }
}

#[test]
fn itr_change_radio_track_and_queue_loop_consumer() {
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    let station = 0x800;
    let mut radio = Radio::default();

    // 1. ChangeRadioTrack skips an active non-conversation line on the Pip-Boy station.
    radio.programmes.insert(
        station,
        Programme {
            on_air: Some(OnAir {
                info: FormId(0x10),
                parts: vec![Part { response: 0, path: Some("radio/a.wav".into()), stereo: Some("radio/a.wav".into()), seconds: 30.0, song: true, gain: 1.0 }],
                part: 0,
                started: 0.0,
            }),
            ..Programme::default()
        },
    );
    rt.game.set_radio_playing(Some(fnv_extender::nvse_itr1::RadioPlaying {
        track: Some(FormId(0x10)),
        file: "radio/a.wav".into(),
        station: Some(FormId(0x801)),
    }));
    rt.game.other.itr.radio_skips = 1;
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 5.0, |_, _| ItrTrackLength::Ready(10.0));
    assert_eq!(rt.game.other.itr.radio_skips, 0, "skip counter drained");
    let on = radio.programmes[&station].on_air.as_ref().unwrap();
    assert!(5.0 >= on.started + on.parts[on.part].seconds, "active line skipped to end");

    // 2. PlayRadioFile starts immediately, QueueRadioTrack follows, SetRadioQueueLoop rotates.
    rt.game.other.itr.radio_queue.push_back("songs/first.ogg".into());
    rt.game.other.itr.radio_queue.push_back("songs/second.wav".into());
    rt.game.other.itr.radio_play_now = Some("songs/first.ogg".into());
    rt.game.other.itr.radio_loop = true;

    step_itr_radio(&mut radio, &mut rt.game, Some(station), 10.0, |_, _| ItrTrackLength::Ready(12.0));
    let inj = radio.itr_injected.as_ref().expect("PlayRadioFile started");
    assert_eq!(inj.vfs_path, "sound\\songs\\first.ogg");
    assert_eq!(rt.game.other.itr.radio_queue.len(), 1);

    // Advance past duration: first.ogg re-queues at back (loop on), second.wav starts.
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 22.0, |_, _| ItrTrackLength::Ready(8.0));
    let inj = radio.itr_injected.as_ref().expect("queued track started");
    assert_eq!(inj.vfs_path, "sound\\songs\\second.wav");
    assert_eq!(rt.game.other.itr.radio_queue.front().map(String::as_str), Some("songs/first.ogg"));

    // ChangeRadioTrack while injected is playing skips to the next queued track (first.ogg again).
    rt.game.other.itr.radio_skips = 1;
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 24.0, |_, _| ItrTrackLength::Ready(12.0));
    let inj = radio.itr_injected.as_ref().expect("looped back to first track");
    assert_eq!(inj.vfs_path, "sound\\songs\\first.ogg");
    assert_eq!(rt.game.other.itr.radio_queue.front().map(String::as_str), Some("songs/second.wav"));

    // Disable loop: finishing tracks drains the queue without re-enqueueing.
    rt.game.other.itr.radio_loop = false;
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 36.0, |_, _| ItrTrackLength::Ready(8.0));
    assert_eq!(radio.itr_injected.as_ref().unwrap().vfs_path, "sound\\songs\\second.wav");
    assert!(rt.game.other.itr.radio_queue.is_empty());
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 44.0, |_, _| ItrTrackLength::Ready(8.0));
    assert!(radio.itr_injected.is_none(), "queue exhausted when loop disabled");

    // Retuning to another station clears any active injected track.
    rt.game.other.itr.radio_play_now = Some("songs/third.ogg".into());
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 50.0, |_, _| ItrTrackLength::Ready(10.0));
    assert!(radio.itr_injected.is_some());
    step_itr_radio(&mut radio, &mut rt.game, Some(0x999), 51.0, |_, _| ItrTrackLength::Ready(10.0));
    assert!(radio.itr_injected.is_none(), "retuning clears injected track");

    // 3. Missing/undecodable VFS track skips cleanly to the next valid queued track,
    // and an all-missing queue drains cleanly even when radio_loop is enabled.
    rt.game.other.itr.radio_loop = true;
    rt.game.other.itr.radio_queue.push_back("songs/missing.ogg".into());
    rt.game.other.itr.radio_queue.push_back("songs/valid.ogg".into());
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 60.0, |_, p| {
        if p.contains("missing") { ItrTrackLength::Missing } else { ItrTrackLength::Ready(15.0) }
    });
    let inj = radio.itr_injected.as_ref().expect("skipped missing track to valid track");
    assert_eq!(inj.vfs_path, "sound\\songs\\valid.ogg");
    assert!(rt.game.other.itr.radio_queue.is_empty(), "missing track not re-enqueued");

    // A pending track that resolves to Missing on a later frame drops cleanly and advances.
    radio.itr_injected = None;
    rt.game.other.itr.radio_queue.push_back("songs/broken_async.ogg".into());
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 70.0, |_, _| ItrTrackLength::Pending);
    assert!(radio.itr_injected.is_some(), "pending track waits while VFS fetch runs");
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 71.0, |_, _| ItrTrackLength::Missing);
    assert!(radio.itr_injected.is_none(), "missing async track dropped without stalling");
    assert!(rt.game.other.itr.radio_queue.is_empty(), "all-missing queue drains without infinite loop");
}

#[test]
fn itr_radio_skip_ends_station_song_and_starts_queued_track() {
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    let station = 0x800;
    let mut radio = Radio::default();
    radio.programmes.insert(
        station,
        Programme {
            on_air: Some(OnAir {
                info: FormId(0x10),
                parts: vec![Part { response: 0, path: Some("radio/song.wav".into()), stereo: Some("radio/song.wav".into()), seconds: 100.0, song: true, gain: 1.0 }],
                part: 0,
                started: 0.0,
            }),
            ..Programme::default()
        },
    );
    rt.game.other.itr.radio_queue.push_back("songs/a.ogg".into());
    rt.game.other.itr.radio_queue.push_back("songs/b.ogg".into());
    rt.game.other.itr.radio_skips = 1;

    // Skip must end the station's running song and start `a.ogg`, not discard `a.ogg`.
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 10.0, |_, _| ItrTrackLength::Ready(15.0));
    let on = radio.programmes[&station].on_air.as_ref().unwrap();
    assert!(10.0 >= on.started + on.parts[on.part].seconds, "station song ended");
    assert_eq!(radio.itr_injected.as_ref().map(|i| i.vfs_path.as_str()), Some("sound\\songs\\a.ogg"));
    assert_eq!(rt.game.other.itr.radio_queue.front().map(String::as_str), Some("songs/b.ogg"));
}

#[test]
fn itr_radio_natural_end_chains_next_queued_and_looped_tracks_while_station_line_runs() {
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    let station = 0x800;
    let mut radio = Radio::default();
    // Keep a long-running station line active throughout to prove natural end is a boundary.
    radio.programmes.insert(
        station,
        Programme {
            on_air: Some(OnAir {
                info: FormId(0x11),
                parts: vec![Part { response: 0, path: Some("radio/long.wav".into()), stereo: Some("radio/long.wav".into()), seconds: 300.0, song: true, gain: 1.0 }],
                part: 0,
                started: 0.0,
            }),
            ..Programme::default()
        },
    );
    rt.game.other.itr.radio_loop = true;
    rt.game.other.itr.radio_play_now = Some("songs/one.ogg".into());
    rt.game.other.itr.radio_queue.push_back("songs/two.ogg".into());

    step_itr_radio(&mut radio, &mut rt.game, Some(station), 10.0, |_, _| ItrTrackLength::Ready(10.0));
    assert_eq!(radio.itr_injected.as_ref().unwrap().vfs_path, "sound\\songs\\one.ogg");

    // Natural end of one.ogg at t=20 while station line still runs until t=300:
    // two.ogg must start immediately, not wait for the station line.
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 20.0, |_, _| ItrTrackLength::Ready(10.0));
    assert_eq!(radio.itr_injected.as_ref().unwrap().vfs_path, "sound\\songs\\two.ogg");
    assert_eq!(rt.game.other.itr.radio_queue.front().map(String::as_str), Some("songs/one.ogg"));

    // Natural end of two.ogg at t=30 loops straight back to one.ogg.
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 30.0, |_, _| ItrTrackLength::Ready(10.0));
    assert_eq!(radio.itr_injected.as_ref().unwrap().vfs_path, "sound\\songs\\one.ogg");
}

#[test]
fn itr_radio_leaves_conversations_alone_handles_utf8_and_holds_music() {
    // 1. UTF-8 character straddling byte 6 must not panic.
    assert_eq!(itr_radio_vfs_path("musiqé.ogg"), "sound\\musiqé.ogg");
    assert_eq!(itr_radio_vfs_path("sound\\musiqé.ogg"), "sound\\musiqé.ogg");

    // 2. Queued track must not start between lines of an active script conversation.
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    let station = 0x800;
    let mut radio = Radio::default();
    radio.programmes.insert(station, Programme { conversation: true, on_air: None, ..Programme::default() });
    rt.game.other.itr.radio_queue.push_back("songs/queued.ogg".into());
    rt.game.other.itr.radio_skips = 1;
    step_itr_radio(&mut radio, &mut rt.game, Some(station), 10.0, |_, _| ItrTrackLength::Ready(10.0));
    assert!(radio.itr_injected.is_none(), "queue waits while conversation is active");
    assert_eq!(rt.game.other.itr.radio_queue.len(), 1, "skip did not pop queue during conversation");

    // 3. pipboy_line_gain counts Track::Injected so game music stays held past MUSIC_HOLD.
    let mut inj_playing = playing_line(station, 0.8);
    inj_playing.track = Track::Injected { seq: 1, path: "sound\\songs\\a.ogg".into() };
    inj_playing.injected = true;
    let playing = HashMap::from([(PIPBOY, inj_playing)]);
    assert_eq!(pipboy_line_gain(&playing, Some((FormId(0x801), station)), 0.5), Some(0.4));

    // 4. clear_itr_injected drops active injected playback on save load.
    radio.itr_injected = Some(ItrInjected {
        station,
        raw_path: "songs/a.ogg".into(),
        vfs_path: "sound\\songs\\a.ogg".into(),
        seq: 1,
        started: 0.0,
        duration: Some(10.0),
    });
    radio.clear_itr_injected();
    assert!(radio.itr_injected.is_none());
}
