//! OpenHaldex offline paths end to end: the simulated unit's mode, changed
//! over its UDS DIDs, shows up identically in every read-only channel
//! OpenTune decodes (CAN broadcast, BLE Status, ESP-NOW OHX status), and CAN
//! frames relayed in an ESP-NOW CANN packet decode like frames read off the
//! bus. All data synthetic.
use opentune_drivetrain::haldex::espnow::{CannPacket, CannSender, OhxStatus, RelayedFrame};
use opentune_drivetrain::haldex::openhaldex::{BleStatus, Broadcast, Mode, OpenHaldexUds};
use opentune_drivetrain::haldex::sim::SimOpenHaldex;
use opentune_drivetrain::haldex::{decode_frame, Bus, HaldexFrame};

#[test]
fn mode_is_consistent_across_every_read_channel() {
    let mut unit = SimOpenHaldex::default();
    for mode in Mode::ALL {
        OpenHaldexUds::new(&mut unit).set_mode(mode).unwrap();

        let b = Broadcast::decode(&unit.broadcast()).unwrap();
        assert_eq!(b.mode, Some(mode));

        let ble = BleStatus::decode(&unit.ble_status(7)).unwrap();
        assert_eq!(ble.mode, Some(mode));
        assert!(ble.controller_enabled);
        assert_eq!(ble.lock_target_pct, mode.nominal_lock_pct().unwrap_or(0));
        assert_eq!(ble.lock_actual_pct, None);

        let ohx = OhxStatus::decode(&unit.ohx_status(9)).unwrap();
        assert_eq!(ohx.mode, Some(mode));
        assert_eq!(ohx.lock_target_pct, ble.lock_target_pct);
        assert_eq!(ohx.slip_pct, [Some(0), Some(1), None, None]);
        assert!(!ohx.flag_names().contains(&"controller-off"));

        // The broadcast decodes the same through the generic CAN decoder.
        match decode_frame(0x6B0, false, &unit.broadcast(), Bus::Auto) {
            Some(HaldexFrame::OpenHaldexBroadcast(x)) => assert_eq!(x, b),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn disabled_controller_is_visible_and_ignores_mode_changes() {
    let mut unit = SimOpenHaldex {
        controller_enabled: false,
        ..Default::default()
    };
    assert!(OpenHaldexUds::new(&mut unit)
        .set_mode(Mode::Split5050)
        .is_err());
    let ohx = OhxStatus::decode(&unit.ohx_status(1)).unwrap();
    assert_eq!(ohx.mode, Some(Mode::Stock));
    assert!(ohx.flag_names().contains(&"controller-off"));
    assert!(
        !BleStatus::decode(&unit.ble_status(1))
            .unwrap()
            .controller_enabled
    );
}

#[test]
fn relayed_frames_decode_like_bus_frames() {
    let unit = SimOpenHaldex::default();
    let frames = vec![
        // Synthetic Allrad_1: engagement raw 0xA8, Gen4 temperature 0x50.
        RelayedFrame {
            id: 0x2C0,
            extended: false,
            data: vec![0x00, 0xA8, 0x00, 0x00, 0x50, 0x00, 0x00, 0x10],
        },
        RelayedFrame {
            id: 0x6B0,
            extended: false,
            data: unit.broadcast().to_vec(),
        },
    ];
    let pkt = CannPacket {
        sender: CannSender::OpenHaldex,
        seq: 1,
        bus: 0,
        lost: 0,
        frames: frames.clone(),
    };
    let back = CannPacket::decode(&pkt.encode()).unwrap();
    for (got, want) in back.frames.iter().zip(&frames) {
        assert_eq!(
            decode_frame(got.id, got.extended, &got.data, Bus::Pq),
            decode_frame(want.id, want.extended, &want.data, Bus::Pq)
        );
    }
    match decode_frame(0x2C0, false, &back.frames[0].data, Bus::Pq) {
        Some(HaldexFrame::StatusPq { gen4_temp_c, .. }) => assert_eq!(gen4_temp_c, Some(20)),
        other => panic!("{other:?}"),
    }
}
