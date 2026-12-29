//! ISO 15765-2 (ISO-TP) transport over a raw CAN link, plus a [`DiagTransport`]
//! implementation on top of it.
//!
//! Hardened against the `python-can-isotp` reference (MIT, reimplemented not
//! copied): flow-control Block Size / STmin are honored on transmit, `WAIT`
//! (0x31) and `OVFLW` (0x32) flow statuses are handled, consecutive-frame
//! sequence numbers are validated with correct 0x0F→0x00 wrap, 11-bit and
//! 29-bit CAN identifiers both work (the [`CanLink`] carries a full `u32` id and
//! nothing here masks it), and malformed frames are rejected instead of
//! panicking or reading out of bounds.
use crate::protocol::canfd::CanFrame;
use crate::protocol::diag::{await_answer, DiagTransport, Leftovers, P2_STAR_MS};
use crate::{Error, Result};

/// ISO-TP PCI (protocol control information) type, in the high nibble of byte 0.
///
/// Shared with the CAN-FD transport ([`crate::protocol::canfd`]); the PCI
/// encoding is identical for classic CAN and CAN-FD ISO-TP.
pub(crate) mod pci {
    pub const SINGLE: u8 = 0x00;
    pub const FIRST: u8 = 0x10;
    pub const CONSECUTIVE: u8 = 0x20;
    pub const FLOW_CONTROL: u8 = 0x30;
    pub const MASK: u8 = 0xF0;
}

/// Flow-control status, in the low nibble of a flow-control frame.
pub(crate) mod flow_status {
    pub const CONTINUE: u8 = 0x0; // ClearToSend
    pub const WAIT: u8 = 0x1;
    pub const OVERFLOW: u8 = 0x2;
}

/// Decode an ISO-TP STmin byte into microseconds (ISO 15765-2 §6.5.5.5).
///
/// * `0x00..=0x7F` → that many milliseconds.
/// * `0xF1..=0xF9` → 100–900 microseconds.
/// * anything else is reserved and, per spec, treated as the maximum (0x7F).
pub(crate) fn stmin_to_micros(stmin: u8) -> u64 {
    match stmin {
        0x00..=0x7F => (stmin as u64) * 1000,
        0xF1..=0xF9 => ((stmin - 0xF0) as u64) * 100,
        _ => 127 * 1000,
    }
}

/// A raw CAN link: send/receive single CAN frames. Provided by a driver.
///
/// Classic CAN drivers implement only [`send_frame`](CanLink::send_frame) and
/// [`recv_frame`](CanLink::recv_frame). CAN-FD metadata (payloads up to 64
/// bytes, the FD/BRS flags) travels through the defaulted
/// [`send_can_frame`](CanLink::send_can_frame) /
/// [`recv_can_frame`](CanLink::recv_can_frame) methods, which the CAN-FD
/// transport ([`crate::protocol::canfd::IsoTpFd`]) uses. The defaults route
/// through the classic byte interface and report classic frames, so existing
/// drivers keep working unchanged; an FD-capable driver overrides
/// [`supports_fd`](CanLink::supports_fd) and the two frame methods to carry the
/// flags natively.
pub trait CanLink {
    fn send_frame(&mut self, id: u32, data: &[u8]) -> Result<()>;
    /// Receive one frame `(id, data)`, waiting up to `timeout_ms`.
    /// Returns [`Error::Timeout`] on expiry.
    fn recv_frame(&mut self, timeout_ms: u64) -> Result<(u32, Vec<u8>)>;

    /// Whether this link can carry CAN-FD frames (data length > 8 and the
    /// bit-rate-switch flag). Classic links return `false`.
    fn supports_fd(&self) -> bool {
        false
    }

    /// Send a CAN frame carrying FD metadata. The default ignores the FD/BRS
    /// flags and sends the payload over the classic byte interface, which is
    /// correct for classic links and classic (≤8-byte) frames.
    fn send_can_frame(&mut self, frame: &CanFrame) -> Result<()> {
        self.send_frame(frame.id, &frame.data)
    }

    /// Receive a CAN frame with FD metadata. The default wraps the classic
    /// [`recv_frame`](CanLink::recv_frame) result as a non-FD frame.
    fn recv_can_frame(&mut self, timeout_ms: u64) -> Result<CanFrame> {
        let (id, data) = self.recv_frame(timeout_ms)?;
        Ok(CanFrame::classic(id, data))
    }
}

/// ISO-TP over an 11/29-bit CAN link. Owns the link so it can be used as a
/// [`DiagTransport`].
pub struct IsoTp {
    link: Box<dyn CanLink>,
    pub tx_id: u32,
    pub rx_id: u32,
    /// Pad every frame to 8 bytes with this byte, if set.
    pub padding: Option<u8>,
    /// Block size we advertise to the ECU when *receiving* (0 = send all CFs
    /// without further flow control).
    pub block_size: u8,
    /// STmin we advertise to the ECU when *receiving*.
    pub st_min: u8,
    /// Maximum number of consecutive `WAIT` (0x31) flow-control frames to
    /// tolerate on transmit before giving up (ISO-TP `N_WFTmax`).
    pub wft_max: u8,
    /// How many response-pending (NRC 0x78) replies to tolerate before the
    /// [`DiagTransport::request`] loop gives up.
    pub max_response_pending: u32,
    /// How long to wait for the next message after a response-pending reply,
    /// ms (P2*). A longer request timeout wins.
    pub response_pending_timeout_ms: u64,
    /// CAN id our flow-control frames go to when *receiving* a multi-frame
    /// reply. `None` (default) uses [`tx_id`](Self::tx_id). Set it when
    /// `tx_id` is a **functional** id: with OBD-II functional addressing
    /// (`tx_id` `0x7DF`, `rx_id` `0x7E8`) ISO 15765-4 sends the flow control
    /// physically, to the responder's request id (`0x7E0`), and an ECU
    /// ignores a flow control on `0x7DF`.
    pub fc_tx_id: Option<u32>,
    leftovers: Leftovers,
}

/// Flow-control parameters received from the ECU during a segmented transmit.
struct FlowControl {
    block_size: u8,
    st_min: u8,
}

impl IsoTp {
    pub fn new(link: Box<dyn CanLink>, tx_id: u32, rx_id: u32) -> Self {
        Self {
            link,
            tx_id,
            rx_id,
            padding: Some(0xAA),
            block_size: 0,
            st_min: 0,
            wft_max: 16,
            max_response_pending: 32,
            response_pending_timeout_ms: P2_STAR_MS,
            fc_tx_id: None,
            leftovers: Leftovers::default(),
        }
    }

    fn pad(&self, mut f: Vec<u8>) -> Vec<u8> {
        if let Some(p) = self.padding {
            while f.len() < 8 {
                f.push(p);
            }
        }
        f
    }

    /// Receive the next frame addressed to us, skipping frames with other ids.
    ///
    /// `timeout_ms` bounds the **whole** wait, not each frame: on a busy bus
    /// (broadcast traffic, a second responder to a functional request) the
    /// unrelated frames keep arriving, and restarting the timeout on each of
    /// them would never time out while the ECU stays silent. On a quiet bus
    /// (a gateway's diagnostic CAN carries nothing until queried) the link's
    /// own timeout ends the wait as before.
    fn recv_from_ecu(&mut self, timeout_ms: u64) -> Result<Vec<u8>> {
        let deadline =
            std::time::Instant::now().checked_add(std::time::Duration::from_millis(timeout_ms));
        let mut wait = timeout_ms;
        loop {
            let (id, data) = self.link.recv_frame(wait)?;
            if id == self.rx_id {
                if data.is_empty() {
                    return Err(Error::Protocol("empty CAN frame".into()));
                }
                return Ok(data);
            }
            if let Some(d) = deadline {
                let left = d.saturating_duration_since(std::time::Instant::now());
                wait = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
                if wait == 0 {
                    return Err(Error::Timeout(timeout_ms));
                }
            }
        }
    }

    /// Sleep for the STmin separation time requested by the ECU. A zero/sub-
    /// millisecond separation is skipped so unit tests and fast links are not
    /// penalized; real hardware links should still see the gap from scheduling.
    fn sleep_st_min(st_min: u8) {
        let micros = stmin_to_micros(st_min);
        if micros > 0 {
            std::thread::sleep(std::time::Duration::from_micros(micros));
        }
    }

    /// Wait for a flow-control frame, honoring `WAIT` (keep waiting, bounded by
    /// `wft_max`) and `OVERFLOW` (abort). A late answer to an earlier request
    /// that failed is skipped.
    fn await_flow_control(&mut self, timeout_ms: u64) -> Result<FlowControl> {
        let mut waits = 0u8;
        let mut skipped = 0u8;
        loop {
            let fc = self.recv_from_ecu(timeout_ms)?;
            if fc[0] & pci::MASK != pci::FLOW_CONTROL {
                if self.leftovers.expected() && skipped < 16 {
                    skipped += 1;
                    continue;
                }
                return Err(Error::Protocol("expected flow control frame".into()));
            }
            match fc[0] & 0x0F {
                flow_status::CONTINUE => {
                    // A valid FC.CTS must carry BS and STmin bytes.
                    if fc.len() < 3 {
                        return Err(Error::Protocol("truncated flow control frame".into()));
                    }
                    return Ok(FlowControl {
                        block_size: fc[1],
                        st_min: fc[2],
                    });
                }
                flow_status::WAIT => {
                    waits += 1;
                    if waits > self.wft_max {
                        return Err(Error::Protocol("too many flow-control WAIT frames".into()));
                    }
                    // Loop and wait for the next flow-control frame.
                }
                flow_status::OVERFLOW => {
                    return Err(Error::Protocol(
                        "flow control OVERFLOW: receiver buffer too small".into(),
                    ));
                }
                other => {
                    return Err(Error::Protocol(format!("reserved flow status 0x{other:X}")));
                }
            }
        }
    }

    /// Send a payload (single frame, or first frame + consecutive frames).
    pub fn send(&mut self, payload: &[u8], timeout_ms: u64) -> Result<()> {
        if payload.is_empty() {
            return Err(Error::Protocol("empty payload".into()));
        }
        if payload.len() <= 7 {
            let mut d = Vec::with_capacity(8);
            d.push(payload.len() as u8);
            d.extend_from_slice(payload);
            let f = self.pad(d);
            return self.link.send_frame(self.tx_id, &f);
        }
        let len = payload.len();
        if len > 0x0FFF {
            return Err(Error::Protocol(
                "payload too large for classic ISO-TP".into(),
            ));
        }
        let mut ff = Vec::with_capacity(8);
        ff.push(pci::FIRST | ((len >> 8) & 0x0F) as u8);
        ff.push((len & 0xFF) as u8);
        ff.extend_from_slice(&payload[..6]);
        let f = self.pad(ff);
        self.link.send_frame(self.tx_id, &f)?;

        // Wait for the first flow-control frame (honors WAIT/OVERFLOW).
        let mut fc = self.await_flow_control(timeout_ms)?;

        let mut sn: u8 = 1;
        let mut idx = 6;
        let mut cfs_in_block: u32 = 0;
        while idx < len {
            let end = (idx + 7).min(len);
            let mut cf = Vec::with_capacity(8);
            cf.push(pci::CONSECUTIVE | (sn & 0x0F));
            cf.extend_from_slice(&payload[idx..end]);
            let f = self.pad(cf);
            self.link.send_frame(self.tx_id, &f)?;
            sn = sn.wrapping_add(1) & 0x0F;
            idx = end;
            cfs_in_block += 1;

            if idx >= len {
                break;
            }
            // Honor the ECU's block size: after `block_size` CFs, wait for the
            // next flow-control frame before continuing (BS == 0 => no limit).
            if fc.block_size != 0 && cfs_in_block >= fc.block_size as u32 {
                fc = self.await_flow_control(timeout_ms)?;
                cfs_in_block = 0;
            } else {
                Self::sleep_st_min(fc.st_min);
            }
        }
        Ok(())
    }

    /// Receive a full ISO-TP payload (single or multi-frame, sending CTS and,
    /// when `block_size` is set, further flow-control frames per block).
    pub fn recv(&mut self, timeout_ms: u64) -> Result<Vec<u8>> {
        let first = self.recv_from_ecu(timeout_ms)?;
        self.recv_rest(first, timeout_ms)
    }

    /// The next message, starting within `first_ms`; `None` for a frame that
    /// starts none (the tail of an aborted message, a stray flow control).
    fn recv_message(&mut self, first_ms: u64, timeout_ms: u64) -> Result<Option<Vec<u8>>> {
        let first = self.recv_from_ecu(first_ms)?;
        if matches!(first[0] & pci::MASK, pci::CONSECUTIVE | pci::FLOW_CONTROL) {
            return Ok(None);
        }
        self.recv_rest(first, timeout_ms).map(Some)
    }

    /// Complete the message whose first frame is `first`.
    fn recv_rest(&mut self, first: Vec<u8>, timeout_ms: u64) -> Result<Vec<u8>> {
        match first[0] & pci::MASK {
            pci::SINGLE => {
                let len = (first[0] & 0x0F) as usize;
                if len == 0 {
                    return Err(Error::Protocol("single frame with zero length".into()));
                }
                if 1 + len > first.len() {
                    return Err(Error::Protocol("single frame length exceeds data".into()));
                }
                Ok(first[1..1 + len].to_vec())
            }
            pci::FIRST => {
                if first.len() < 8 {
                    return Err(Error::Protocol("truncated first frame".into()));
                }
                let len = (((first[0] & 0x0F) as usize) << 8) | first[1] as usize;
                if len <= 7 {
                    return Err(Error::Protocol(
                        "first frame used for a payload that fits a single frame".into(),
                    ));
                }
                let mut out = Vec::with_capacity(len);
                out.extend_from_slice(&first[2..8]);

                self.send_flow_control()?;

                // CF sequence numbers start at 1 after the FF and wrap 0xF→0x0.
                let mut expected_sn: u8 = 1;
                let mut cfs_in_block: u32 = 0;
                while out.len() < len {
                    let cf = self.recv_from_ecu(timeout_ms)?;
                    if cf[0] & pci::MASK != pci::CONSECUTIVE {
                        return Err(Error::Protocol("expected consecutive frame".into()));
                    }
                    let sn = cf[0] & 0x0F;
                    if sn != expected_sn {
                        return Err(Error::Protocol(format!(
                            "consecutive-frame sequence error: expected {expected_sn}, got {sn}"
                        )));
                    }
                    expected_sn = expected_sn.wrapping_add(1) & 0x0F;

                    let remaining = len - out.len();
                    let take = remaining.min(cf.len().saturating_sub(1));
                    out.extend_from_slice(&cf[1..1 + take]);

                    cfs_in_block += 1;
                    if out.len() < len
                        && self.block_size != 0
                        && cfs_in_block >= self.block_size as u32
                    {
                        self.send_flow_control()?;
                        cfs_in_block = 0;
                    }
                }
                Ok(out)
            }
            _ => Err(Error::Protocol("unexpected ISO-TP PCI".into())),
        }
    }

    /// Send a Clear-To-Send flow-control frame advertising our BS/STmin.
    fn send_flow_control(&mut self) -> Result<()> {
        let fc = self.pad(vec![
            pci::FLOW_CONTROL | flow_status::CONTINUE,
            self.block_size,
            self.st_min,
        ]);
        self.link
            .send_frame(self.fc_tx_id.unwrap_or(self.tx_id), &fc)
    }
}

impl DiagTransport for IsoTp {
    fn request(&mut self, req: &[u8], timeout_ms: u64) -> Result<Vec<u8>> {
        let mut leftovers = std::mem::take(&mut self.leftovers);
        leftovers.before_send(self.rx_id, || self.link.recv_frame(1));
        self.leftovers = leftovers;
        // Sent once. responsePending (0x78) for this service extends the wait;
        // replies to anything else are leftovers and are skipped.
        let (pending_ms, max) = (self.response_pending_timeout_ms, self.max_response_pending);
        let mut late = Vec::new();
        let r = self.send(req, timeout_ms).and_then(|()| {
            await_answer(req, timeout_ms, pending_ms, max, &mut late, |ms| {
                self.recv_message(ms, timeout_ms)
            })
        });
        self.leftovers.keep(late);
        if r.is_err() {
            self.leftovers.arm();
        }
        r
    }

    fn take_late_replies(&mut self) -> Vec<Vec<u8>> {
        self.leftovers.take_late()
    }
}

#[cfg(test)]
#[allow(clippy::type_complexity)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    /// A scripted CAN endpoint: returns queued frames on recv, records sends
    /// into a shared log the test can inspect after the exchange.
    struct FakeEcu {
        to_tester: VecDeque<(u32, Vec<u8>)>,
        sent: Rc<RefCell<Vec<(u32, Vec<u8>)>>>,
        rx_id: u32,
    }

    impl FakeEcu {
        fn new(
            rx_id: u32,
            frames: Vec<(u32, Vec<u8>)>,
        ) -> (Self, Rc<RefCell<Vec<(u32, Vec<u8>)>>>) {
            let sent = Rc::new(RefCell::new(Vec::new()));
            (
                Self {
                    to_tester: VecDeque::from(frames),
                    sent: sent.clone(),
                    rx_id,
                },
                sent,
            )
        }
    }

    impl CanLink for FakeEcu {
        fn send_frame(&mut self, id: u32, data: &[u8]) -> Result<()> {
            self.sent.borrow_mut().push((id, data.to_vec()));
            Ok(())
        }
        fn recv_frame(&mut self, _timeout_ms: u64) -> Result<(u32, Vec<u8>)> {
            self.to_tester
                .pop_front()
                .map(|(_, d)| (self.rx_id, d))
                .ok_or(Error::Timeout(0))
        }
    }

    /// The tester-transmitted frames' data payloads, in order.
    fn sent_frames(log: &Rc<RefCell<Vec<(u32, Vec<u8>)>>>) -> Vec<Vec<u8>> {
        log.borrow().iter().map(|(_, d)| d.clone()).collect()
    }

    /// An ECU that answers `22 hi lo` with `62 hi lo <n>`, n counting its
    /// answers. The first reply is late: it reaches the tester only after the
    /// next request went out.
    #[derive(Default)]
    struct LateEcu {
        inbox: VecDeque<Vec<u8>>,
        held: Option<Vec<u8>>,
        requests: Rc<RefCell<Vec<Vec<u8>>>>,
    }

    impl CanLink for LateEcu {
        fn send_frame(&mut self, _id: u32, data: &[u8]) -> Result<()> {
            let n = self.requests.borrow().len() as u8;
            self.requests.borrow_mut().push(data.to_vec());
            let reply = vec![0x04, 0x62, data[2], data[3], n];
            if n == 0 {
                self.held = Some(reply);
            } else {
                self.inbox.extend(self.held.take());
                self.inbox.push_back(reply);
            }
            Ok(())
        }
        fn recv_frame(&mut self, timeout_ms: u64) -> Result<(u32, Vec<u8>)> {
            self.inbox
                .pop_front()
                .map(|d| (0x7E8, d))
                .ok_or(Error::Timeout(timeout_ms))
        }
    }

    /// One late reply must not shift every later exchange by one.
    #[test]
    fn a_late_reply_is_not_taken_for_the_next_answer() {
        let ecu = LateEcu::default();
        let requests = ecu.requests.clone();
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        assert!(matches!(
            tp.request(&[0x22, 0xF1, 0x90], 50),
            Err(Error::Timeout(_))
        ));
        for did in 0x87..0x8Eu8 {
            let r = tp.request(&[0x22, 0xF1, did], 50).unwrap();
            assert_eq!(r[..3], [0x62, 0xF1, did]);
        }
        // Each request went out exactly once.
        assert_eq!(requests.borrow().len(), 8);
        // A session recorder can still see it, once.
        assert_eq!(tp.take_late_replies(), [vec![0x62, 0xF1, 0x90, 0]]);
        assert!(tp.take_late_replies().is_empty());
    }

    /// Reading the same DID again and again: the late reply cannot be told
    /// from the next one, but the lag it causes must not last.
    #[test]
    fn a_late_reply_to_the_same_request_does_not_lag_forever() {
        let mut tp = IsoTp::new(Box::new(LateEcu::default()), 0x7E0, 0x7E8);
        assert!(tp.request(&[0x22, 0xF1, 0x90], 50).is_err());
        let seen: Vec<u8> = (0..4)
            .map(|_| tp.request(&[0x22, 0xF1, 0x90], 50).unwrap()[3])
            .collect();
        assert_eq!(seen, [0, 2, 3, 4], "from the second read on, own answers");
    }

    /// After responsePending the wait is P2* (5 s), not the short P2 the
    /// caller gave, and the request is not sent again.
    #[test]
    fn after_response_pending_the_wait_is_extended() {
        struct Slow(Rc<RefCell<Vec<u64>>>, Rc<RefCell<u32>>, u32);
        impl CanLink for Slow {
            fn send_frame(&mut self, _id: u32, _data: &[u8]) -> Result<()> {
                *self.1.borrow_mut() += 1;
                Ok(())
            }
            fn recv_frame(&mut self, timeout_ms: u64) -> Result<(u32, Vec<u8>)> {
                self.0.borrow_mut().push(timeout_ms);
                self.2 += 1;
                match self.2 {
                    1 => Ok((0x7E8, vec![0x03, 0x7F, 0x31, 0x78])),
                    // The routine takes 3 s.
                    _ if timeout_ms < 3000 => Err(Error::Timeout(timeout_ms)),
                    _ => Ok((0x7E8, vec![0x04, 0x71, 0x01, 0xFF, 0x00])),
                }
            }
        }
        let (waits, sent) = (Rc::default(), Rc::default());
        let link = Slow(Rc::clone(&waits), Rc::clone(&sent), 0);
        let mut tp = IsoTp::new(Box::new(link), 0x7E0, 0x7E8);
        assert_eq!(
            tp.request(&[0x31, 0x01, 0xFF, 0x00], 200).unwrap(),
            [0x71, 0x01, 0xFF, 0x00]
        );
        assert!(waits.borrow()[0] <= 200, "{waits:?}");
        assert_eq!(*sent.borrow(), 1);
    }

    #[test]
    fn response_pending_is_echo_checked() {
        // 0x78 for this RDBI is waited out ...
        let (ecu, _log) = FakeEcu::new(
            0x7E8,
            vec![
                (0x7E8, vec![0x03, 0x7F, 0x22, 0x78]),
                (0x7E8, vec![0x03, 0x62, 0x12, 0x34]),
            ],
        );
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        assert_eq!(
            tp.request(&[0x22, 0x12, 0x34], 100).unwrap(),
            vec![0x62, 0x12, 0x34]
        );
        // ... and a 0x78 for another service (0x10) is a leftover: skipped.
        let (ecu, _log) = FakeEcu::new(
            0x7E8,
            vec![
                (0x7E8, vec![0x03, 0x7F, 0x10, 0x78]),
                (0x7E8, vec![0x03, 0x62, 0x12, 0x34]),
            ],
        );
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        assert_eq!(
            tp.request(&[0x22, 0x12, 0x34], 100).unwrap(),
            vec![0x62, 0x12, 0x34]
        );
        // With no answer of our own behind it, that is a timeout.
        let (ecu, _log) = FakeEcu::new(0x7E8, vec![(0x7E8, vec![0x03, 0x7F, 0x10, 0x78])]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        assert!(matches!(
            tp.request(&[0x22, 0x12, 0x34], 100),
            Err(Error::Timeout(_))
        ));
    }

    #[test]
    fn single_frame_round_trip() {
        let (ecu, _log) = FakeEcu::new(0x7E8, vec![(0x7E8, vec![0x03, 0x62, 0x12, 0x34])]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        tp.send(&[0x22, 0x12, 0x34], 100).unwrap();
        let resp = tp.recv(100).unwrap();
        assert_eq!(resp, vec![0x62, 0x12, 0x34]);
    }

    #[test]
    fn multiframe_send_and_recv() {
        // ECU will: 1) send flow-control after our first frame,
        //           2) answer a 10-byte response as FF + one CF.
        let fc = (0x7E8, vec![0x30, 0x00, 0x00]);
        let resp_ff = (0x7E8, vec![0x10, 0x0A, 0, 1, 2, 3, 4, 5]);
        let resp_cf = (0x7E8, vec![0x21, 6, 7, 8, 9, 0xAA, 0xAA, 0xAA]);
        let (ecu, _log) = FakeEcu::new(0x7E8, vec![fc, resp_ff, resp_cf]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);

        // Send a 12-byte payload -> first frame + consecutive frame(s).
        let payload: Vec<u8> = (0..12).collect();
        tp.send(&payload, 100).unwrap();

        // Receive the 10-byte multi-frame response.
        let resp = tp.recv(100).unwrap();
        assert_eq!(resp, (0u8..10).collect::<Vec<u8>>());
    }

    #[test]
    fn stmin_decode_matches_spec() {
        assert_eq!(stmin_to_micros(0x00), 0);
        assert_eq!(stmin_to_micros(0x0A), 10_000); // 10 ms
        assert_eq!(stmin_to_micros(0x7F), 127_000); // 127 ms
        assert_eq!(stmin_to_micros(0xF1), 100); // 100 µs
        assert_eq!(stmin_to_micros(0xF9), 900); // 900 µs
        assert_eq!(stmin_to_micros(0xFF), 127_000); // reserved -> max
    }

    #[test]
    fn send_honors_block_size_and_waits_for_second_fc() {
        // 20-byte payload: FF (6 bytes) + 2 CFs (7 each). With BS=1 the ECU
        // sends one FC, then another FC after the first CF.
        let fc1 = (0x7E8, vec![0x30, 0x01, 0x00]); // BS=1, STmin=0
        let fc2 = (0x7E8, vec![0x30, 0x01, 0x00]);
        let (ecu, log) = FakeEcu::new(0x7E8, vec![fc1, fc2]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        let payload: Vec<u8> = (0..20).collect();
        tp.send(&payload, 100).unwrap();

        // 3 frames were sent by the tester: FF, CF#1, CF#2.
        let sent = sent_frames(&log);
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0][0] & pci::MASK, pci::FIRST);
        assert_eq!(sent[1][0], pci::CONSECUTIVE | 1);
        assert_eq!(sent[2][0], pci::CONSECUTIVE | 2);
    }

    #[test]
    fn send_overflow_flow_control_errors() {
        let fc = (0x7E8, vec![0x32, 0x00, 0x00]); // OVERFLOW
        let (ecu, _log) = FakeEcu::new(0x7E8, vec![fc]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        let payload: Vec<u8> = (0..12).collect();
        let err = tp.send(&payload, 100).unwrap_err();
        assert!(matches!(err, Error::Protocol(_)));
    }

    #[test]
    fn send_wait_flow_control_then_continue() {
        // ECU asks us to wait once (0x31) before clearing us to send.
        let wait = (0x7E8, vec![0x31, 0x00, 0x00]);
        let cts = (0x7E8, vec![0x30, 0x00, 0x00]);
        let (ecu, log) = FakeEcu::new(0x7E8, vec![wait, cts]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        let payload: Vec<u8> = (0..12).collect();
        tp.send(&payload, 100).unwrap();
        // FF + one CF for a 12-byte payload.
        assert_eq!(sent_frames(&log).len(), 2);
    }

    #[test]
    fn recv_sequence_number_wrap() {
        // A long response forces the CF sequence number past 0x0F and back to
        // 0x00. Length picked so the last CF carries SN == 0.
        // FF holds 6 bytes; each CF holds 7. After 15 CFs (SN 1..=0xF) we have
        // 6 + 15*7 = 111 bytes; a 16th CF (SN 0) is needed for anything longer.
        let total = 6 + 16 * 7; // 118 bytes -> 16 CFs, last SN wraps to 0
        let mut frames: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut ff = vec![0x10 | ((total >> 8) & 0x0F) as u8, (total & 0xFF) as u8];
        ff.extend(0u8..6);
        frames.push((0x7E8, ff));
        let mut produced = 6usize;
        let mut sn = 1u8;
        while produced < total {
            let n = (total - produced).min(7);
            let mut cf = vec![pci::CONSECUTIVE | (sn & 0x0F)];
            cf.extend((0..n).map(|i| (produced + i) as u8));
            while cf.len() < 8 {
                cf.push(0xAA);
            }
            frames.push((0x7E8, cf));
            produced += n;
            sn = sn.wrapping_add(1) & 0x0F;
        }
        let (ecu, _log) = FakeEcu::new(0x7E8, frames);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        let resp = tp.recv(100).unwrap();
        assert_eq!(resp.len(), total);
        let expected: Vec<u8> = (0..total).map(|i| i as u8).collect();
        assert_eq!(resp, expected);
    }

    #[test]
    fn recv_sequence_number_gap_is_error() {
        // FF announces 10 bytes but the CF uses SN 2 instead of 1.
        let ff = (0x7E8, vec![0x10, 0x0A, 0, 1, 2, 3, 4, 5]);
        let bad_cf = (0x7E8, vec![0x22, 6, 7, 8, 9, 0xAA, 0xAA, 0xAA]);
        let (ecu, _log) = FakeEcu::new(0x7E8, vec![ff, bad_cf]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x7E0, 0x7E8);
        let err = tp.recv(100).unwrap_err();
        assert!(matches!(err, Error::Protocol(_)));
    }

    #[test]
    fn extended_29bit_ids_work() {
        let (ecu, log) = FakeEcu::new(0x18DAF110, vec![(0x18DAF110, vec![0x03, 0x62, 0x12, 0x34])]);
        let mut tp = IsoTp::new(Box::new(ecu), 0x18DA10F1, 0x18DAF110);
        tp.send(&[0x22, 0x12, 0x34], 100).unwrap();
        let resp = tp.recv(100).unwrap();
        assert_eq!(resp, vec![0x62, 0x12, 0x34]);
        // The tester sent on the full 29-bit id, not a masked 11-bit value.
        assert_eq!(log.borrow()[0].0, 0x18DA10F1);
    }
}
