use std::sync::{Arc, atomic};

/// Tests that a client stays connected and usable after requesting dumps
#[test]
fn client_usable_after_dump() {
    let name = minidumper::SocketName::path("client_usable_after_dump");

    let mut server = minidumper::Server::with_name(name).unwrap();

    #[derive(Default)]
    struct State {
        dumps: atomic::AtomicUsize,
        disconnects: atomic::AtomicUsize,
        messages: parking_lot::Mutex<Vec<String>>,
    }

    struct Server(Arc<State>);

    impl minidumper::ServerHandler for Server {
        fn create_minidump_file(
            &self,
        ) -> Result<(std::fs::File, std::path::PathBuf), std::io::Error> {
            // The dump itself does not matter, only the round trip
            self.0.dumps.fetch_add(1, atomic::Ordering::SeqCst);
            Err(std::io::Error::other("no dump"))
        }

        fn on_minidump_created(
            &self,
            _result: Result<minidumper::MinidumpBinary, minidumper::Error>,
        ) -> minidumper::LoopAction {
            panic!("should not be called");
        }

        fn on_message(&self, _kind: u32, buffer: Vec<u8>) {
            self.0
                .messages
                .lock()
                .push(String::from_utf8(buffer).unwrap());
        }

        fn on_client_disconnected(&self, _num_clients: usize) -> minidumper::LoopAction {
            self.0.disconnects.fetch_add(1, atomic::Ordering::SeqCst);
            minidumper::LoopAction::Continue
        }
    }

    let state = Arc::new(State::default());

    let shutdown = Arc::new(atomic::AtomicBool::new(false));
    let is_shutdown = shutdown.clone();
    let server_loop = std::thread::spawn({
        let handler = Server(state.clone());
        move || server.run(Box::new(handler), &is_shutdown, None)
    });

    let client = Arc::new(minidumper::Client::with_name(name).unwrap());

    #[allow(unsafe_code)]
    let handler = crash_handler::CrashHandler::attach(unsafe {
        let client = client.clone();
        crash_handler::make_crash_event(move |cc: &crash_handler::CrashContext| {
            crash_handler::CrashEventResult::Handled(client.request_dump(cc).is_ok())
        })
    })
    .unwrap();

    for _ in 0..2 {
        cfg_if::cfg_if! {
            if #[cfg(any(target_os = "linux", target_os = "android"))] {
                let handled = matches!(
                    handler.simulate_signal(crash_handler::Signal::Trap as u32),
                    crash_handler::CrashEventResult::Handled(true)
                );
            } else if #[cfg(target_os = "windows")] {
                let handled = matches!(
                    handler.simulate_exception(None),
                    crash_handler::CrashEventResult::Handled(true)
                );
            } else if #[cfg(target_os = "macos")] {
                let handled = handler.simulate_exception(None);
            }
        }

        assert!(handled, "dump request failed");
    }

    client.ping().expect("ping after dump");
    client
        .send_message(1, "after dump")
        .expect("send message after dump");
    // The server answers a ping only after it has handled earlier messages
    client.ping().expect("ping after message");

    drop(handler);
    shutdown.store(true, atomic::Ordering::Relaxed);
    server_loop.join().unwrap().unwrap();

    assert_eq!(state.dumps.load(atomic::Ordering::SeqCst), 2);
    assert_eq!(state.disconnects.load(atomic::Ordering::SeqCst), 0);
    assert_eq!(*state.messages.lock(), ["after dump"]);
}
