//! The Haldex Gen4 read over the core TP2.0 stack, proving the channel
//! lifecycle fix: one open channel is reused for identification + trouble codes
//! + every measuring group, and when the channel breaks mid-read the reader
//! restarts the KWP session on the one re-opened channel instead of leaving a
//! per-operation channel churn the on-car unit refuses with "no free
//! resources".
//!
//! Everything between `read_gen4` and the simulated CAN frames is production
//! code: a real `Tp20Channel` (setup, ACK windows, keep-alive, teardown) over
//! the core `Tp20Ecu` module simulator wrapping the scripted `SimGen4`.
use opentune_core::protocol::tp20sim::Tp20EcuConfig;
use opentune_drivetrain::haldex::gen4::{
    read_gen4, Gen4ReadOptions, GenerationHint, KWP_SESSION, TP20_SETUP_ID,
};
use opentune_drivetrain::haldex::sim::{
    open_sim_channel, open_sim_channel_resetting, sim_bus, SimGen4, SIM_TESTER_TX_ID,
};
use std::sync::{Arc, Mutex};

type Unit = Arc<Mutex<SimGen4>>;

fn unit() -> Unit {
    let mut u = SimGen4::default();
    u.dtcs = vec![(1234, 0x23)];
    Arc::new(Mutex::new(u))
}

fn read_only(u: &Unit) {
    for s in u.lock().unwrap().services() {
        assert!(
            matches!(s, 0x10 | 0x1A | 0x18 | 0x21),
            "non-read service 0x{s:02X} sent"
        );
    }
}

fn opts() -> Gen4ReadOptions {
    // Groups 1 and 3 are implemented by the simulated unit, 125 is raw; 126
    // (the default) is not implemented, so it is left out to keep the read
    // fully successful.
    Gen4ReadOptions {
        groups: vec![1, 3, 125],
        read_dtcs: true,
        timeout_ms: 500,
        id_timeout_ms: 500,
    }
}

/// Identification + trouble codes + three measuring groups all ride **one**
/// channel setup. A real Haldex holds only one channel and refuses a second
/// concurrent one ("no free resources"); because the reader never opens a
/// channel per operation, `setups == 1` across the whole session and nothing
/// is refused.
#[test]
fn one_channel_is_reused_for_identify_dtcs_and_every_group() {
    let u = unit();
    let ecu = sim_bus(u.clone(), Tp20EcuConfig::default());
    let mut ch = open_sim_channel(ecu.clone(), 0).unwrap();

    let r = read_gen4(&mut ch, &opts());
    ch.close();

    assert!(r.responded(), "{r:?}");
    assert!(r.session_error.is_none());
    assert_eq!(r.reestablished, 0, "a healthy read needs no recovery");
    let id = r.identity.as_ref().unwrap();
    assert_eq!(id.part_number, "0AY907554C");
    assert_eq!(id.generation, GenerationHint::Gen4);
    assert_eq!(id.component, "Haldex SIMULATED");
    let dtcs = r.dtcs.as_ref().unwrap();
    assert_eq!((dtcs[0].vag_number, dtcs[0].status), (1234, 0x23));
    assert_eq!(r.groups.len(), 3);
    assert!(r.groups.iter().all(|g| g.error.is_none()), "{:?}", r.groups);
    assert_eq!(r.groups[0].values[0].value, Some(45.0)); // group 1 oil temp
    assert_eq!(r.groups[1].values.len(), 4); // group 3

    read_only(&u);
    let e = ecu.lock().unwrap();
    assert_eq!(e.setups, 1, "the one channel was reused, never re-opened");
    assert_eq!(e.disconnects, 1, "closed once at the end");
    assert!(e.errors.is_empty(), "{:?}", e.errors);
    // The tester only ever transmitted on the setup broadcast and its channel.
    assert!(e
        .log
        .iter()
        .all(|(id, _)| *id == TP20_SETUP_ID || *id == SIM_TESTER_TX_ID));
}

/// The channel breaks in the middle of the read (the on-car symptom: the
/// identification request is the one that fails). The reader restarts the KWP
/// session on the re-opened channel and finishes the read; trouble codes and
/// the groups answer in the new session. This is the recovery that keeps the
/// whole read on one logical channel rather than cascading into refused
/// per-operation re-setups.
#[test]
fn a_broken_channel_mid_read_is_reopened_and_the_session_restarted() {
    let u = unit();
    // Request 0 is the session start; request 1 is the identification read:
    // the module tears the channel down (A8) instead of answering it, exactly
    // like the on-car identify failure.
    let ecu = sim_bus(
        u.clone(),
        Tp20EcuConfig {
            break_on_request: Some(1),
            ..Tp20EcuConfig::default()
        },
    );
    // A real module gives a re-opened channel the default (no) session, so the
    // read only succeeds if the reader restarts the session.
    let mut ch = open_sim_channel_resetting(ecu.clone(), u.clone(), 0).unwrap();

    let r = read_gen4(&mut ch, &opts());
    ch.close();

    assert!(r.responded(), "identify recovered after the break: {r:?}");
    assert_eq!(r.identity.as_ref().unwrap().part_number, "0AY907554C");
    assert_eq!(r.reestablished, 1, "restarted the session exactly once");
    assert!(r.session_error.is_none(), "the restart succeeded");
    let dtcs = r.dtcs.as_ref().unwrap();
    assert_eq!((dtcs[0].vag_number, dtcs[0].status), (1234, 0x23));
    assert!(r.groups.iter().all(|g| g.error.is_none()), "{:?}", r.groups);

    read_only(&u);
    let e = ecu.lock().unwrap();
    assert_eq!(e.setups, 2, "the one channel was re-opened once");
    // The session start was sent twice: the first open and the restart after
    // the break. No per-operation channel churn beyond that single recovery.
    let sessions = u
        .lock()
        .unwrap()
        .seen
        .iter()
        .filter(|req| req.first() == Some(&0x10) && req.get(1) == Some(&KWP_SESSION))
        .count();
    assert_eq!(sessions, 2, "session restarted on the re-opened channel");
}
