use super::*;
use crate::backend::FakeBackend;
use crate::notify::NoopNotifier;
use std::fs;
use std::io::Write;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn wait_until(timeout: Duration, mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

fn text(value: &str) -> ClipboardContent {
    ClipboardContent {
        text: Some(value.into()),
        ..Default::default()
    }
}

/// Two services joined over loopback, each with its own fake clipboard.
struct Pair {
    _dir: tempfile::TempDir,
    listen: Handle,
    connect: Handle,
    listen_clip: FakeBackend,
    connect_clip: FakeBackend,
    listen_cache: PathBuf,
    connect_cache: PathBuf,
}

impl Pair {
    fn start() -> Self {
        Self::start_with(|_| {})
    }

    fn start_with(adjust: impl Fn(&mut Settings)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("clipboard.key");
        crypto::write_key(&key, &crypto::generate_key()).unwrap();
        let address = format!("127.0.0.1:{}", free_port());
        let listen_cache = dir.path().join("listen-cache");
        let connect_cache = dir.path().join("connect-cache");
        let mut listen_settings = Settings::with_defaults(
            Role::Hub,
            address.clone(),
            "",
            key.clone(),
            listen_cache.clone(),
            "listen",
        );
        let mut connect_settings = Settings::with_defaults(
            Role::Client,
            "",
            address,
            key,
            connect_cache.clone(),
            "connect",
        );
        adjust(&mut listen_settings);
        adjust(&mut connect_settings);
        let listen_clip = FakeBackend::new();
        let connect_clip = FakeBackend::new();
        let listen = start_with_notifier(
            listen_settings,
            Box::new(listen_clip.clone()),
            Arc::new(NoopNotifier),
        )
        .unwrap();
        let connect = start_with_notifier(
            connect_settings,
            Box::new(connect_clip.clone()),
            Arc::new(NoopNotifier),
        )
        .unwrap();
        let pair = Self {
            _dir: dir,
            listen,
            connect,
            listen_clip,
            connect_clip,
            listen_cache,
            connect_cache,
        };
        assert!(
            wait_until(Duration::from_secs(10), || pair.listen.status().connected
                && pair.connect.status().connected),
            "peers did not connect: {:?} / {:?}",
            pair.listen.status(),
            pair.connect.status()
        );
        pair
    }
}

#[test]
fn text_html_and_image_are_pushed_in_both_directions() {
    let pair = Pair::start();
    let rich = ClipboardContent {
        text: Some("飞书 消息".into()),
        html: Some("<b>飞书</b> 消息".into()),
        image: Some(vec![7u8; 200 * 1024]),
        files: Vec::new(),
    };
    pair.listen_clip.set_local(rich.clone());
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect_clip
        .writes()
        .contains(&rich)));

    pair.connect_clip.set_local(text("reply"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .listen_clip
        .writes()
        .contains(&text("reply"))));
}

#[test]
fn a_received_item_is_not_echoed_and_idle_stays_silent() {
    let pair = Pair::start();
    pair.listen_clip.set_local(text("once"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect
        .status()
        .received_count
        == 1));
    thread::sleep(Duration::from_secs(2));
    assert_eq!(pair.listen.status().sent_count, 1);
    assert_eq!(
        pair.connect.status().sent_count,
        0,
        "the write must not echo back"
    );
    assert_eq!(pair.listen.status().received_count, 0);
}

#[test]
fn the_same_text_is_sent_again_after_a_remote_copy() {
    let pair = Pair::start();
    pair.listen_clip.set_local(text("A"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect
        .status()
        .received_count
        == 1));
    pair.connect_clip.set_local(text("B"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .listen
        .status()
        .received_count
        == 1));
    pair.listen_clip.set_local(text("A"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect
        .status()
        .received_count
        == 2));
}

#[test]
fn oversized_text_is_skipped_and_the_session_stays_up() {
    let pair = Pair::start();
    pair.listen_clip
        .set_local(text(&"x".repeat(MAX_TEXT_BYTES as usize + 1)));
    thread::sleep(Duration::from_millis(600));
    assert_eq!(pair.connect.status().received_count, 0);
    pair.listen_clip.set_local(text("small"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect_clip
        .writes()
        .contains(&text("small"))));
    assert!(pair.listen.status().connected);
}

fn sample_files(root: &Path) -> Vec<PathBuf> {
    let folder = root.join("资料");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::write(folder.join("sub/a.txt"), b"alpha").unwrap();
    fs::write(folder.join("empty"), b"").unwrap();
    let single = root.join("b.bin");
    fs::write(&single, vec![3u8; 100 * 1024]).unwrap();
    vec![folder, single]
}

fn copy_files(pair: &Pair, files: Vec<PathBuf>) {
    pair.listen_clip.set_local(ClipboardContent {
        files,
        ..Default::default()
    });
    assert!(
        wait_until(Duration::from_secs(5), || pair
            .connect_clip
            .offered_id()
            .is_some()),
        "files were not announced"
    );
}

#[test]
fn files_are_only_announced_until_the_peer_pastes() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    copy_files(&pair, sample_files(source.path()));
    thread::sleep(Duration::from_millis(500));
    assert!(
        !pair.connect_cache.exists() || fs::read_dir(&pair.connect_cache).unwrap().count() == 0,
        "nothing may be transferred before a paste"
    );
    assert_eq!(pair.connect.status().received_count, 0);

    let paths = pair
        .connect_clip
        .paste_files(Duration::from_secs(5))
        .unwrap();
    assert_eq!(paths.len(), 2);
    let named = |name: &str| {
        paths
            .iter()
            .find(|path| path.ends_with(name))
            .unwrap()
            .clone()
    };
    assert_eq!(fs::read(named("资料").join("sub/a.txt")).unwrap(), b"alpha");
    assert_eq!(fs::read(named("资料").join("empty")).unwrap(), b"");
    assert_eq!(fs::read(named("b.bin")).unwrap().len(), 100 * 1024);

    // A second paste is served from the cache.
    let again = pair
        .connect_clip
        .paste_files(Duration::from_millis(50))
        .unwrap();
    assert_eq!(again, paths);
    assert_eq!(pair.connect.status().received_count, 1);
}

#[test]
fn a_slow_paste_reports_progress_and_the_next_paste_succeeds() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    copy_files(&pair, sample_files(source.path()));
    assert_eq!(
        pair.connect_clip.paste_files(Duration::ZERO),
        Err(FetchError::InProgress)
    );
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect_clip
        .paste_files(Duration::from_millis(50))
        .is_ok()));
}

#[test]
fn a_file_changed_after_the_copy_fails_the_paste() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    let files = sample_files(source.path());
    copy_files(&pair, files.clone());
    fs::write(&files[1], b"shorter").unwrap();
    let result = pair.connect_clip.paste_files(Duration::from_secs(5));
    assert!(matches!(result, Err(FetchError::Failed(_))), "{result:?}");
    assert!(pair.connect.status().connected);
}

#[test]
fn a_new_copy_replaces_announced_files() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    copy_files(&pair, sample_files(source.path()));
    pair.listen_clip.set_local(text("newer"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect_clip
        .writes()
        .contains(&text("newer"))));
    assert!(pair.connect_clip.offered_id().is_none());
}

#[test]
fn clearing_the_cache_refetches_on_the_next_paste() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    copy_files(&pair, sample_files(source.path()));
    let paths = pair
        .connect_clip
        .paste_files(Duration::from_secs(5))
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || pair
        .connect
        .status()
        .cache_bytes
        > 0));
    pair.connect.clear_cache();
    assert!(wait_until(Duration::from_secs(2), || paths
        .iter()
        .all(|path| !path.exists())));
    assert_eq!(pair.connect.status().cache_bytes, 0);
    let again = pair
        .connect_clip
        .paste_files(Duration::from_secs(5))
        .unwrap();
    assert!(again.iter().all(|path| path.exists()));
    let _ = &pair.listen_cache;
}

#[test]
fn a_silent_peer_is_dropped_and_a_new_connection_takes_over() {
    let dir = tempfile::tempdir().unwrap();
    let key_path = dir.path().join("clipboard.key");
    let key = crypto::generate_key();
    crypto::write_key(&key_path, &key).unwrap();
    let address = format!("127.0.0.1:{}", free_port());
    let mut settings = Settings::with_defaults(
        Role::Hub,
        address.clone(),
        "",
        key_path.clone(),
        dir.path().join("cache"),
        "listen",
    );
    settings.silence_timeout = Duration::from_secs(1);
    let clip = FakeBackend::new();
    let listen =
        start_with_notifier(settings, Box::new(clip.clone()), Arc::new(NoopNotifier)).unwrap();

    // An authenticated client that never says Hello occupies the slot.
    let stream = TcpStream::connect(&address).unwrap();
    let (_silent, _session) = handshake(stream, true, &key).unwrap();
    thread::sleep(Duration::from_millis(300));
    assert!(!listen.status().connected);

    let peer_clip = FakeBackend::new();
    let connect = start_with_notifier(
        Settings::with_defaults(
            Role::Client,
            "",
            address,
            key_path,
            dir.path().join("peer-cache"),
            "connect",
        ),
        Box::new(peer_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(10), || listen
        .status()
        .connected
        && connect.status().connected));
    peer_clip.set_local(text("after takeover"));
    assert!(wait_until(Duration::from_secs(5), || clip
        .writes()
        .contains(&text("after takeover"))));
}

#[test]
fn a_wrong_key_never_connects() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.key");
    let bad = dir.path().join("bad.key");
    crypto::write_key(&good, &crypto::generate_key()).unwrap();
    crypto::write_key(&bad, &crypto::generate_key()).unwrap();
    let address = format!("127.0.0.1:{}", free_port());
    let listen = start_with_notifier(
        Settings::with_defaults(
            Role::Hub,
            address.clone(),
            "",
            good,
            dir.path().join("a"),
            "listen",
        ),
        Box::new(FakeBackend::new()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    let connect = start_with_notifier(
        Settings::with_defaults(Role::Client, "", address, bad, dir.path().join("b"), "c"),
        Box::new(FakeBackend::new()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    thread::sleep(Duration::from_secs(2));
    assert!(!listen.status().connected && !connect.status().connected);
    assert!(connect.status().last_error.is_some());
}

#[test]
fn manual_suspension_discards_both_directions_and_resume_does_not_replay() {
    let pair = Pair::start();
    pair.listen.set_manual_suspend(true);
    assert!(wait_until(Duration::from_secs(2), || {
        let status = pair.listen.status();
        status.suspended && status.suspended_by.as_deref() == Some("manual")
    }));

    pair.listen_clip.set_local(text("paused-local"));
    pair.connect_clip.set_local(text("paused-peer"));
    thread::sleep(Duration::from_millis(1500));
    assert!(
        !pair.connect_clip.writes().contains(&text("paused-local")),
        "a local copy must not be sent while paused"
    );
    assert!(
        !pair.listen_clip.writes().contains(&text("paused-peer")),
        "peer content must not be written while paused"
    );
    assert_eq!(pair.listen.status().sent_count, 0);
    assert_eq!(pair.listen.status().received_count, 0);

    pair.listen.set_manual_suspend(false);
    assert!(wait_until(Duration::from_secs(2), || !pair
        .listen
        .status()
        .suspended));
    thread::sleep(Duration::from_millis(800));
    assert!(
        !pair.connect_clip.writes().contains(&text("paused-local")),
        "resume must not replay a pre-pause local copy"
    );
    assert!(
        !pair.listen_clip.writes().contains(&text("paused-peer")),
        "resume must not replay pre-pause peer content"
    );

    pair.listen_clip.set_local(text("after-resume"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect_clip
        .writes()
        .contains(&text("after-resume"))));
}

#[test]
fn a_detected_remote_session_suspends_until_the_recovery_delay_ends() {
    let pair = Pair::start_with(|settings| {
        settings.suspend.recover_delay = Duration::from_millis(150);
    });
    let _ = pair
        .listen
        .events
        .send(Event::RemoteSession(Some("uuremote-server".into())));
    assert!(wait_until(Duration::from_secs(2), || {
        let status = pair.listen.status();
        status.suspended && status.suspended_by.as_deref() == Some("uuremote-server")
    }));

    let _ = pair.listen.events.send(Event::RemoteSession(None));
    thread::sleep(Duration::from_millis(20));
    assert!(
        pair.listen.status().suspended,
        "the recovery delay must keep the bridge paused"
    );
    assert!(wait_until(Duration::from_secs(2), || !pair
        .listen
        .status()
        .suspended));
}

#[test]
fn manual_resume_does_not_override_an_active_remote_session() {
    let pair = Pair::start_with(|settings| {
        settings.suspend.recover_delay = Duration::from_millis(50);
    });
    let _ = pair
        .listen
        .events
        .send(Event::RemoteSession(Some("uuremote-server".into())));
    assert!(wait_until(Duration::from_secs(2), || pair
        .listen
        .status()
        .suspended));
    pair.listen.set_manual_suspend(true);
    assert!(wait_until(Duration::from_secs(2), || {
        pair.listen.status().suspended_by.as_deref() == Some("manual")
    }));
    pair.listen.set_manual_suspend(false);
    thread::sleep(Duration::from_millis(50));
    let status = pair.listen.status();
    assert!(status.suspended);
    assert_eq!(status.suspended_by.as_deref(), Some("uuremote-server"));
}

#[test]
fn manual_resume_after_the_session_ended_clears_the_pause() {
    let pair = Pair::start_with(|settings| {
        settings.suspend.recover_delay = Duration::from_millis(50);
    });
    let _ = pair
        .listen
        .events
        .send(Event::RemoteSession(Some("uuremote-server".into())));
    assert!(wait_until(Duration::from_secs(2), || pair
        .listen
        .status()
        .suspended));
    pair.listen.set_manual_suspend(true);
    let _ = pair.listen.events.send(Event::RemoteSession(None));
    thread::sleep(Duration::from_millis(100));
    assert!(pair.listen.status().suspended);
    assert_eq!(pair.listen.status().suspended_by.as_deref(), Some("manual"));

    pair.listen.set_manual_suspend(false);
    assert!(wait_until(Duration::from_secs(2), || !pair
        .listen
        .status()
        .suspended));
}

#[test]
fn files_over_the_limit_are_not_announced() {
    let pair = Pair::start_with(|settings| settings.max_transfer_bytes = 1024);
    let source = tempfile::tempdir().unwrap();
    pair.listen_clip.set_local(ClipboardContent {
        files: sample_files(source.path()),
        ..Default::default()
    });
    thread::sleep(Duration::from_millis(800));
    assert!(pair.connect_clip.offered_id().is_none());
    assert_eq!(pair.listen.status().sent_count, 0);
}

#[test]
fn replayed_noise_message_1_does_not_evict_live_peer() {
    let dir = tempfile::tempdir().unwrap();
    let key_path = dir.path().join("clipboard.key");
    let key = crypto::generate_key();
    crypto::write_key(&key_path, &key).unwrap();
    let address = format!("127.0.0.1:{}", free_port());

    let listen_clip = FakeBackend::new();
    let connect_clip = FakeBackend::new();
    let listen = start_with_notifier(
        Settings::with_defaults(
            Role::Hub,
            address.clone(),
            "",
            key_path.clone(),
            dir.path().join("listen-cache"),
            "listen",
        ),
        Box::new(listen_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    let connect = start_with_notifier(
        Settings::with_defaults(
            Role::Client,
            "",
            address.clone(),
            key_path,
            dir.path().join("connect-cache"),
            "connect",
        ),
        Box::new(connect_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(10), || listen
        .status()
        .connected
        && connect.status().connected));

    // Craft a valid Noise NNpsk0 Message 1 (identical to what a passive LAN
    // observer captures) and send it without ever sending an ee-authenticated
    // Hello. The live peer must remain connected and unaffected.
    let mut attacker = TcpStream::connect(&address).unwrap();
    let mut noise = snow::Builder::new("Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s".parse().unwrap())
        .psk(0, &key)
        .build_initiator()
        .unwrap();
    let mut msg1 = vec![0u8; 256];
    let len = noise.write_message(&[], &mut msg1).unwrap();
    attacker.write_all(&(len as u16).to_be_bytes()).unwrap();
    attacker.write_all(&msg1[..len]).unwrap();
    attacker.flush().unwrap();

    // Give the responder time to process the replayed handshake message.
    thread::sleep(Duration::from_millis(300));
    assert!(listen.status().connected);
    assert!(connect.status().connected);

    connect_clip.set_local(text("still-alive-after-replay"));
    assert!(wait_until(Duration::from_secs(5), || listen_clip
        .writes()
        .contains(&text("still-alive-after-replay"))));
    drop(attacker);
}

#[test]
fn listen_mode_rapid_stop_and_restart_rebinds_port_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let key_path = dir.path().join("clipboard.key");
    crypto::write_key(&key_path, &crypto::generate_key()).unwrap();
    let address = format!("127.0.0.1:{}", free_port());

    for iteration in 0..5 {
        let mut handle = start_with_notifier(
            Settings::with_defaults(
                Role::Hub,
                address.clone(),
                "",
                key_path.clone(),
                dir.path().join(format!("cache-{iteration}")),
                "listen",
            ),
            Box::new(FakeBackend::new()),
            Arc::new(NoopNotifier),
        )
        .unwrap_or_else(|error| panic!("rebind failed on iteration {iteration}: {error}"));
        handle.stop();
    }
}

#[test]
fn oversized_file_manifest_notifies_without_dropping_connection() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    let folder = source.path().join("many_files_with_longer_names_folder");
    fs::create_dir(&folder).unwrap();
    // Create enough files so the serialized FileOffer JSON exceeds 60 KiB
    // while staying well within MAX_MANIFEST_ENTRIES (4096) and 1 GiB.
    for index in 0..1_200 {
        fs::write(
            folder.join(format!("file_entry_padding_name_{index:04}.txt")),
            b"x",
        )
        .unwrap();
    }
    pair.listen_clip.set_local(ClipboardContent {
        files: vec![folder],
        ..Default::default()
    });
    thread::sleep(Duration::from_millis(800));
    assert!(pair.connect_clip.offered_id().is_none());
    assert!(pair.listen.status().connected);
    assert!(pair.connect.status().connected);

    // Subsequent text copies must still sync over the intact connection.
    pair.listen_clip.set_local(text("still-connected"));
    assert!(wait_until(Duration::from_secs(5), || pair
        .connect_clip
        .writes()
        .contains(&text("still-connected"))));
}

#[test]
fn fetching_files_while_peer_is_suspended_fails_promptly() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    copy_files(&pair, sample_files(source.path()));

    pair.listen.set_manual_suspend(true);
    assert!(wait_until(Duration::from_secs(2), || pair
        .listen
        .status()
        .suspended));

    let result = pair.connect_clip.paste_files(Duration::from_secs(3));
    assert!(
        matches!(result, Err(FetchError::Failed(_))),
        "fetch against paused peer must fail instead of hanging: {result:?}"
    );
    assert!(pair.connect.status().transfer.is_none());
}

#[test]
fn duplicate_changed_events_with_take_backend_do_not_drop_copies_or_offered_files() {
    /// Mirrors the Windows/Linux `latest.take()` semantics: returns `Err` when
    /// a duplicate `Changed` event arrives after `latest` was already consumed.
    #[derive(Clone, Default)]
    struct TakeBackend {
        inner: Arc<Mutex<TakeState>>,
    }
    #[derive(Default)]
    struct TakeState {
        latest: Option<crate::backend::ReadContent>,
        events: Option<Sender<BackendEvent>>,
        offered: Option<(String, Fetcher)>,
    }
    impl Backend for TakeBackend {
        fn watch(&mut self, events: Sender<BackendEvent>) -> Result<(), String> {
            self.inner.lock().unwrap().events = Some(events);
            Ok(())
        }
        fn read(&mut self) -> Result<crate::backend::ReadContent, String> {
            self.inner
                .lock()
                .unwrap()
                .latest
                .take()
                .ok_or_else(|| "no unread clipboard change".into())
        }
        fn write(&mut self, _content: &ClipboardContent) -> Result<(), String> {
            self.inner.lock().unwrap().latest = None;
            Ok(())
        }
        fn offer_files(&mut self, id: &str, fetcher: Fetcher) -> Result<(), String> {
            let mut state = self.inner.lock().unwrap();
            state.offered = Some((id.to_owned(), fetcher));
            state.latest = None;
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let key_path = dir.path().join("clipboard.key");
    crypto::write_key(&key_path, &crypto::generate_key()).unwrap();
    let address = format!("127.0.0.1:{}", free_port());

    let listen_backend = TakeBackend::default();
    let connect_clip = FakeBackend::new();
    let listen = start_with_notifier(
        Settings::with_defaults(
            Role::Hub,
            address.clone(),
            "",
            key_path.clone(),
            dir.path().join("listen-cache"),
            "listen",
        ),
        Box::new(listen_backend.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    let connect = start_with_notifier(
        Settings::with_defaults(
            Role::Client,
            "",
            address,
            key_path,
            dir.path().join("connect-cache"),
            "connect",
        ),
        Box::new(connect_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(10), || listen
        .status()
        .connected
        && connect.status().connected));

    // Queue a local copy followed by duplicate `Changed` events (like Windows
    // firing multiple WM_CLIPBOARDUPDATE messages). The second `Changed` hits
    // an already-taken `latest` (`Err`), and must NOT clear `guard.pending`.
    {
        let mut state = listen_backend.inner.lock().unwrap();
        state.latest = Some(crate::backend::ReadContent {
            content: text("coalesced-copy"),
            remote_origin: false,
            sensitive: false,
        });
        let events = state.events.as_ref().unwrap();
        let _ = events.send(BackendEvent::Changed);
        let _ = events.send(BackendEvent::Changed);
    }
    assert!(wait_until(Duration::from_secs(5), || connect_clip
        .writes()
        .contains(&text("coalesced-copy"))));

    // Announce files from `connect` to `listen`, then deliver a stale `Changed`
    // event with empty `latest` on `listen`. `remote_files` must survive and paste.
    let source = tempfile::tempdir().unwrap();
    connect_clip.set_local(ClipboardContent {
        files: sample_files(source.path()),
        ..Default::default()
    });
    assert!(wait_until(Duration::from_secs(5), || listen_backend
        .inner
        .lock()
        .unwrap()
        .offered
        .is_some()));
    {
        let state = listen_backend.inner.lock().unwrap();
        let _ = state.events.as_ref().unwrap().send(BackendEvent::Changed);
    }
    thread::sleep(Duration::from_millis(100));
    let (id, fetcher) = listen_backend
        .inner
        .lock()
        .unwrap()
        .offered
        .clone()
        .unwrap();
    let paths = fetcher.fetch(&id, Duration::from_secs(5)).unwrap();
    assert_eq!(paths.len(), 2);

    // Remote write, then copy while suspended (must drain `latest` without
    // syncing), then resume and copy locally (must sync cleanly).
    connect_clip.set_local(text("from-peer-before-suspend"));
    assert!(wait_until(Duration::from_secs(5), || listen
        .status()
        .received_count
        >= 2));

    listen.set_manual_suspend(true);
    {
        let mut state = listen_backend.inner.lock().unwrap();
        state.latest = Some(crate::backend::ReadContent {
            content: text("copied-while-paused"),
            remote_origin: false,
            sensitive: false,
        });
        let _ = state.events.as_ref().unwrap().send(BackendEvent::Changed);
    }
    assert!(wait_until(Duration::from_secs(2), || listen_backend
        .inner
        .lock()
        .unwrap()
        .latest
        .is_none()));
    assert!(!connect_clip.writes().contains(&text("copied-while-paused")));

    listen.set_manual_suspend(false);
    {
        let mut state = listen_backend.inner.lock().unwrap();
        state.latest = Some(crate::backend::ReadContent {
            content: text("copied-after-resume"),
            remote_origin: false,
            sensitive: false,
        });
        let _ = state.events.as_ref().unwrap().send(BackendEvent::Changed);
    }
    assert!(wait_until(Duration::from_secs(5), || connect_clip
        .writes()
        .contains(&text("copied-after-resume"))));
}

#[test]
fn sensitive_copy_clears_previously_offered_local_files() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    copy_files(&pair, sample_files(source.path()));

    // User copies a password on the sender: no Offer is sent to the peer,
    // yet the sender MUST disarm `local_files` so a later Fetch fails.
    pair.listen_clip.set_sensitive(text("top-secret-password"));
    thread::sleep(Duration::from_millis(300));

    let result = pair.connect_clip.paste_files(Duration::from_secs(3));
    assert!(
        matches!(result, Err(FetchError::Failed(_))),
        "stale local_files must not be served after a sensitive local copy: {result:?}"
    );
}

#[cfg(unix)]
#[test]
fn toctou_symlink_swap_between_copy_and_paste_is_rejected() {
    let pair = Pair::start();
    let source = tempfile::tempdir().unwrap();
    let files = sample_files(source.path());
    copy_files(&pair, files.clone());

    // Replace the copied file with a symlink to an unrelated secret file
    // after FileOffer was announced and before the peer pastes.
    let secret = source.path().join("outside-secret.bin");
    fs::write(&secret, vec![9u8; 100 * 1024]).unwrap();
    fs::remove_file(&files[1]).unwrap();
    std::os::unix::fs::symlink(&secret, &files[1]).unwrap();

    let result = pair.connect_clip.paste_files(Duration::from_secs(5));
    assert!(
        matches!(result, Err(FetchError::Failed(_))),
        "FileSender must refuse to follow a TOCTOU symlink swap: {result:?}"
    );
    assert!(pair.connect.status().connected);
}

#[test]
fn responder_handshake_enforces_overall_deadline_on_slow_hello() {
    let key = crypto::generate_key();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let client_thread = thread::spawn(move || {
        let mut client = TcpStream::connect(addr).unwrap();
        let _session = Session::initiator(&mut client, &key).unwrap();
        // Trickle a 2-byte length announcing a 100-byte Hello ciphertext, then
        // send 1 byte every 50ms to attempt resetting a per-read timeout.
        let _ = client.write_all(&100u16.to_be_bytes());
        for _ in 0..100 {
            if client.write_all(&[0u8]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    });

    let (server, _) = listener.accept().unwrap();
    let started = Instant::now();
    let result =
        responder_handshake_with_deadline(server, &key, started + Duration::from_millis(250));
    let elapsed = started.elapsed();
    assert!(result.is_err());
    assert!(
        elapsed < Duration::from_secs(1),
        "slow Hello trickle should fail near overall deadline, took {elapsed:?}"
    );
    let _ = client_thread.join();
}

#[test]
fn hub_broadcasts_text_and_relays_on_demand_files_across_multiple_clients() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("link.key");
    crypto::write_key(&key, &crypto::generate_key()).unwrap();
    let address = format!("127.0.0.1:{}", free_port());

    let hub_clip = FakeBackend::new();
    let client_a_clip = FakeBackend::new();
    let client_b_clip = FakeBackend::new();

    let hub = start_with_notifier(
        Settings::with_defaults(
            Role::Hub,
            address.clone(),
            "",
            key.clone(),
            dir.path().join("hub-cache"),
            "hub",
        ),
        Box::new(hub_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    let client_a = start_with_notifier(
        Settings::with_defaults(
            Role::Client,
            "",
            address.clone(),
            key.clone(),
            dir.path().join("a-cache"),
            "client-a",
        ),
        Box::new(client_a_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    let client_b = start_with_notifier(
        Settings::with_defaults(
            Role::Client,
            "",
            address,
            key,
            dir.path().join("b-cache"),
            "client-b",
        ),
        Box::new(client_b_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();

    assert!(wait_until(Duration::from_secs(10), || {
        hub.status().connected_peers.len() == 2
            && client_a.status().connected
            && client_b.status().connected
    }));

    // 1. Hub -> both Client A and Client B.
    hub_clip.set_local(text("from-hub"));
    assert!(wait_until(Duration::from_secs(5), || {
        client_a_clip.writes().contains(&text("from-hub"))
            && client_b_clip.writes().contains(&text("from-hub"))
    }));

    // 2. Client A -> Hub + relayed to Client B (without echoing back to A).
    let a_writes_before = client_a_clip.writes().len();
    client_a_clip.set_local(text("from-a"));
    assert!(wait_until(Duration::from_secs(5), || {
        hub_clip.writes().contains(&text("from-a"))
            && client_b_clip.writes().contains(&text("from-a"))
    }));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(client_a_clip.writes().len(), a_writes_before);

    // 3. Client A copies a file -> Client B pastes on demand -> Hub relays it.
    let src_dir = tempfile::tempdir().unwrap();
    let src_file = src_dir.path().join("shared.txt");
    fs::write(&src_file, b"hello star hub relay!").unwrap();
    client_a_clip.set_local(ClipboardContent {
        files: vec![src_file],
        ..Default::default()
    });
    assert!(wait_until(Duration::from_secs(5), || {
        client_b_clip.offered_id().is_some()
    }));
    let pasted = client_b_clip
        .paste_files(Duration::from_secs(5))
        .expect("client B should receive relayed file");
    assert_eq!(pasted.len(), 1);
    assert_eq!(fs::read(&pasted[0]).unwrap(), b"hello star hub relay!");
}

#[test]
fn hub_skips_disabled_peers_during_clipboard_broadcast() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("link.key");
    crypto::write_key(&key, &crypto::generate_key()).unwrap();
    let address = format!("127.0.0.1:{}", free_port());

    let hub_clip = FakeBackend::new();
    let enabled_clip = FakeBackend::new();
    let disabled_clip = FakeBackend::new();

    let mut hub_settings = Settings::with_defaults(
        Role::Hub,
        address.clone(),
        "",
        key.clone(),
        dir.path().join("hub-cache"),
        "hub",
    );
    hub_settings.disabled_peers.insert("peer-muted".into());

    let hub = start_with_notifier(
        hub_settings,
        Box::new(hub_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    let peer_ok = start_with_notifier(
        Settings::with_defaults(
            Role::Client,
            "",
            address.clone(),
            key.clone(),
            dir.path().join("ok-cache"),
            "peer-ok",
        ),
        Box::new(enabled_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();
    let peer_muted = start_with_notifier(
        Settings::with_defaults(
            Role::Client,
            "",
            address,
            key,
            dir.path().join("muted-cache"),
            "peer-muted",
        ),
        Box::new(disabled_clip.clone()),
        Arc::new(NoopNotifier),
    )
    .unwrap();

    assert!(wait_until(Duration::from_secs(10), || {
        hub.status().connected_peers.len() == 2
            && peer_ok.status().connected
            && peer_muted.status().connected
    }));

    hub_clip.set_local(text("selective-sync"));
    assert!(wait_until(Duration::from_secs(5), || {
        enabled_clip.writes().contains(&text("selective-sync"))
    }));
    thread::sleep(Duration::from_millis(300));
    assert!(disabled_clip.writes().is_empty());
}
