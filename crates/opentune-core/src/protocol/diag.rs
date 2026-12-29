//! Request/response diagnostic transport abstraction and NRC helpers.
use crate::{Error, Result};
use std::time::Instant;

/// One UDS/KWP request → response exchange. Implemented over ISO-TP (CAN) or
/// K-line by the drivers. Negative responses surface as [`Error::NegativeResponse`].
pub trait DiagTransport {
    fn request(&mut self, req: &[u8], timeout_ms: u64) -> Result<Vec<u8>>;

    /// The late replies skipped since the last call: answers to an earlier
    /// request that came after its timeout. For a session recorder; a
    /// transport that cannot tell returns none (the default).
    fn take_late_replies(&mut self) -> Vec<Vec<u8>> {
        Vec::new()
    }
}

/// Whether `resp` is a responsePending (`7F <sid> 78`) for *this* request:
/// the transport should keep waiting (bounded) for the final reply. A 0x78
/// echoing another service belongs to a different exchange and is not a
/// reason to wait (the client reports it as mis-correlated).
pub fn is_response_pending(req: &[u8], resp: &[u8]) -> bool {
    resp.len() >= 3 && resp[0] == 0x7F && resp[2] == 0x78 && req.first() == Some(&resp[1])
}

/// Whether `resp` can be the answer to `req`: a positive response to its
/// service (`sid + 0x40`), or a negative one echoing it. For services whose
/// answer names what was read or written (DIDs, OBD PIDs, KWP identifiers)
/// that must match too.
///
/// `false` means a leftover: the reply to an earlier request that came after
/// its timeout. Taking it for the current answer would shift every later
/// exchange by one. Replies too short or malformed to tell are not called
/// leftovers, and request ids outside the request/`+0x40` scheme have no rule.
pub fn answers(req: &[u8], resp: &[u8]) -> bool {
    let (Some(&sid), Some(&head)) = (req.first(), resp.first()) else {
        return false;
    };
    if sid & 0x40 != 0 {
        return true;
    }
    if head == 0x7F {
        return resp.len() < 3 || resp[1] == sid;
    }
    if head != sid + 0x40 {
        return false;
    }
    match sid {
        // Any requested DID: an ECU may leave out ones it does not have.
        0x22 if resp.len() >= 3 => req[1..].chunks(2).any(|did| did == &resp[1..3]),
        0x2E | 0x2F if resp.len() >= 3 && req.len() >= 3 => req[1..3] == resp[1..3],
        // OBD PIDs / info types: likewise any of the requested ones.
        0x01 | 0x02 | 0x09 if resp.len() >= 2 => req[1..].contains(&resp[1]),
        // Sub-function, KWP identification option, KWP local identifier.
        0x19 | 0x1A | 0x21 if resp.len() >= 2 && req.len() >= 2 => req[1] & 0x7F == resp[1] & 0x7F,
        _ => true,
    }
}

/// **P2\*** (ISO 14229-2): how long an ECU may take for its next message after
/// a responsePending, ms.
pub const P2_STAR_MS: u64 = 5000;

/// Leftover replies and stray frames skipped in one exchange before giving up.
const MAX_LEFTOVERS: u32 = 256;

/// Late replies kept for [`DiagTransport::take_late_replies`]; more are only
/// skipped.
const MAX_LATE: usize = 8;

/// Wait for the answer to `req`, already sent, for up to `timeout_ms`. The
/// receive loop shared by the ISO-TP transports; it only listens, so a
/// request is never repeated.
///
/// `recv(ms)` returns the next complete message starting within `ms`, or
/// `None` for a frame that starts no message. Leftovers ([`answers`]) do not
/// extend the wait and are added to `late`; a responsePending restarts it
/// with `pending_ms`, at most `max_pending` times.
pub(crate) fn await_answer(
    req: &[u8],
    timeout_ms: u64,
    pending_ms: u64,
    max_pending: u32,
    late: &mut Vec<Vec<u8>>,
    mut recv: impl FnMut(u64) -> Result<Option<Vec<u8>>>,
) -> Result<Vec<u8>> {
    let mut wait = timeout_ms;
    let mut since = Instant::now();
    let (mut pending, mut leftovers) = (0u32, 0u32);
    while leftovers < MAX_LEFTOVERS {
        let spent = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
        let left = wait.saturating_sub(spent);
        // Always listen once, also with a zero timeout.
        if left == 0 && (pending > 0 || leftovers > 0) {
            break;
        }
        let resp = match recv(left) {
            Ok(r) => r,
            Err(Error::Timeout(_)) => break,
            Err(e) => return Err(e),
        };
        match resp {
            Some(r) if is_response_pending(req, &r) => {
                pending += 1;
                if pending >= max_pending {
                    break;
                }
                wait = pending_ms.max(timeout_ms);
                since = Instant::now();
            }
            Some(r) if answers(req, &r) => return Ok(r),
            other => {
                leftovers += 1;
                if late.len() < MAX_LATE {
                    late.extend(other);
                }
            }
        }
    }
    Err(Error::Timeout(wait))
}

/// Clears replies that arrived after their request had timed out.
///
/// Armed by a failed exchange; while armed, [`before_send`](Self::before_send)
/// discards what is queued. It disarms after a few exchanges with nothing
/// left over, so a healthy link pays nothing.
#[derive(Debug, Default)]
pub(crate) struct Leftovers {
    armed: u8,
    late: Vec<Vec<u8>>,
}

impl Leftovers {
    const ROUNDS: u8 = 3;

    /// The last exchange failed: its answer may still come.
    pub fn arm(&mut self) {
        self.armed = Self::ROUNDS;
    }

    /// Whether an answer to an earlier request may still be on its way.
    pub fn expected(&self) -> bool {
        self.armed > 0
    }

    /// Remember skipped late replies, a few at most.
    pub fn keep(&mut self, late: Vec<Vec<u8>>) {
        let room = MAX_LATE.saturating_sub(self.late.len());
        self.late.extend(late.into_iter().take(room));
    }

    /// The remembered late replies, once.
    pub fn take_late(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.late)
    }

    /// Discard queued frames (`recv` returns a frame's id and data), bounded in
    /// number and time so a busy bus cannot hold up the request.
    pub fn before_send(&mut self, rx_id: u32, mut recv: impl FnMut() -> Result<(u32, Vec<u8>)>) {
        if self.armed == 0 {
            return;
        }
        let start = Instant::now();
        let mut found = false;
        for _ in 0..MAX_LEFTOVERS {
            match recv() {
                Ok((id, data)) if id == rx_id => {
                    found = true;
                    // A whole reply in one frame; longer ones are only skipped.
                    if let [pci @ 1..=7, rest @ ..] = data.as_slice() {
                        if let Some(r) = rest.get(..usize::from(*pci)) {
                            self.keep(vec![r.to_vec()]);
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
            if start.elapsed().as_millis() >= 50 {
                break;
            }
        }
        self.armed = if found { Self::ROUNDS } else { self.armed - 1 };
    }
}

/// Validate a response against the request service id. Returns Ok for a
/// positive response (`sid + 0x40`), else a descriptive error.
pub fn check_response(req_sid: u8, resp: &[u8]) -> Result<()> {
    if resp.is_empty() {
        return Err(Error::Protocol("empty response".into()));
    }
    if resp[0] == 0x7F {
        // A well-formed negative response is `7F <echoed sid> <nrc>`.
        // Anything shorter cannot carry the echoed service id and NRC, so it is
        // malformed rather than a placeholder/out-of-range read (python-udsoncan
        // treats a short 0x7F as an invalid response).
        if resp.len() < 3 {
            return Err(Error::Protocol("truncated negative response".into()));
        }
        // The second byte must echo the requested service id. A different id
        // means the response is correlated to another request, not an NRC for
        // this service, so surface it as a protocol error naming both ids.
        let echoed_sid = resp[1];
        if echoed_sid != req_sid {
            return Err(Error::Protocol(format!(
                "mis-correlated negative response: echoed service 0x{echoed_sid:02X} \
                 does not match request service 0x{req_sid:02X}"
            )));
        }
        let code = resp[2];
        return Err(Error::NegativeResponse {
            service: req_sid,
            code,
            name: nrc_name(code),
        });
    }
    if resp[0] != req_sid.wrapping_add(0x40) {
        return Err(Error::Protocol(format!(
            "unexpected response service 0x{:02X} to request 0x{:02X}",
            resp[0], req_sid
        )));
    }
    Ok(())
}

/// Human-readable name for a KWP/UDS negative-response code.
///
/// The table follows ISO 14229-1 Annex A (cross-checked against
/// `python-udsoncan`'s `ResponseCode`): the full common range (0x10–0x94)
/// including the manufacturer-conditions band (0x81–0x94) that an ECU uses to
/// refuse a routine or reset while the engine is running / voltage is out of
/// range. ISO reserved / vendor-specific codes map to a descriptive bucket.
pub fn nrc_name(code: u8) -> &'static str {
    match code {
        0x10 => "generalReject",
        0x11 => "serviceNotSupported",
        0x12 => "subFunctionNotSupported",
        0x13 => "incorrectMessageLengthOrInvalidFormat",
        0x14 => "responseTooLong",
        0x21 => "busyRepeatRequest",
        0x22 => "conditionsNotCorrect",
        0x24 => "requestSequenceError",
        0x25 => "noResponseFromSubnetComponent",
        0x26 => "failurePreventsExecutionOfRequestedAction",
        0x31 => "requestOutOfRange",
        0x33 => "securityAccessDenied",
        0x34 => "authenticationRequired",
        0x35 => "invalidKey",
        0x36 => "exceededNumberOfAttempts",
        0x37 => "requiredTimeDelayNotExpired",
        0x38 => "secureDataTransmissionRequired",
        0x39 => "secureDataTransmissionNotAllowed",
        0x3A => "secureDataVerificationFailed",
        0x50 => "certificateVerificationFailedInvalidTimePeriod",
        0x51 => "certificateVerificationFailedInvalidSignature",
        0x52 => "certificateVerificationFailedInvalidChainOfTrust",
        0x53 => "certificateVerificationFailedInvalidType",
        0x54 => "certificateVerificationFailedInvalidFormat",
        0x55 => "certificateVerificationFailedInvalidContent",
        0x56 => "certificateVerificationFailedInvalidScope",
        0x57 => "certificateVerificationFailedInvalidCertificate",
        0x58 => "ownershipVerificationFailed",
        0x59 => "challengeCalculationFailed",
        0x5A => "settingAccessRightsFailed",
        0x5B => "sessionKeyCreationDerivationFailed",
        0x5C => "configurationDataUsageFailed",
        0x5D => "deAuthenticationFailed",
        0x70 => "uploadDownloadNotAccepted",
        0x71 => "transferDataSuspended",
        0x72 => "generalProgrammingFailure",
        0x73 => "wrongBlockSequenceCounter",
        0x78 => "requestCorrectlyReceivedResponsePending",
        0x7E => "subFunctionNotSupportedInActiveSession",
        0x7F => "serviceNotSupportedInActiveSession",
        0x81 => "rpmTooHigh",
        0x82 => "rpmTooLow",
        0x83 => "engineIsRunning",
        0x84 => "engineIsNotRunning",
        0x85 => "engineRunTimeTooLow",
        0x86 => "temperatureTooHigh",
        0x87 => "temperatureTooLow",
        0x88 => "vehicleSpeedTooHigh",
        0x89 => "vehicleSpeedTooLow",
        0x8A => "throttlePedalTooHigh",
        0x8B => "throttlePedalTooLow",
        0x8C => "transmissionRangeNotInNeutral",
        0x8D => "transmissionRangeNotInGear",
        0x8F => "brakeSwitchNotClosed",
        0x90 => "shifterLeverNotInPark",
        0x91 => "torqueConverterClutchLocked",
        0x92 => "voltageTooHigh",
        0x93 => "voltageTooLow",
        0x94 => "resourceTemporarilyNotAvailable",
        // Codes outside the mapped points (ISO reserved 0x95–0xEF and
        // manufacturer-specific 0xF0–0xFE) stay "unknown" so callers can tell a
        // named ISO condition from a vendor/reserved code.
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;

    #[test]
    fn positive_response_ok() {
        assert!(check_response(0x22, &[0x62, 0x01, 0x02]).is_ok());
    }

    #[test]
    fn negative_response_maps_code() {
        let e = check_response(0x27, &[0x7F, 0x27, 0x35]).unwrap_err();
        match e {
            Error::NegativeResponse {
                service: 0x27,
                code: 0x35,
                name,
            } => {
                assert_eq!(name, "invalidKey");
            }
            other => panic!("wrong error: {other:?}"),
        }
    }

    #[test]
    fn truncated_negative_response_is_protocol_error() {
        // `7F` alone, and `7F <sid>` without an NRC byte, are both malformed:
        // they must not read an out-of-range/placeholder NRC.
        for resp in [&[0x7F][..], &[0x7F, 0x27][..]] {
            match check_response(0x27, resp) {
                Err(Error::Protocol(msg)) => {
                    assert!(
                        msg.contains("truncated negative response"),
                        "unexpected message: {msg}"
                    );
                }
                other => panic!("expected truncated protocol error, got {other:?}"),
            }
        }
    }

    #[test]
    fn mis_correlated_negative_response_is_protocol_error() {
        // 0x7F echoing a different service id (0x31) than requested (0x27) is a
        // mis-correlated response, not an NRC for service 0x27.
        match check_response(0x27, &[0x7F, 0x31, 0x35]) {
            Err(Error::Protocol(msg)) => {
                assert!(msg.contains("0x31"), "message should name echoed id: {msg}");
                assert!(
                    msg.contains("0x27"),
                    "message should name request id: {msg}"
                );
            }
            other => panic!("expected mis-correlation protocol error, got {other:?}"),
        }
    }

    #[test]
    fn wrong_positive_service_id_is_protocol_error() {
        // Positive response whose SID is not `req_sid + 0x40`.
        assert!(matches!(
            check_response(0x22, &[0x63, 0x01, 0x02]),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn response_pending_must_echo_the_service() {
        assert!(is_response_pending(&[0x31, 0x01], &[0x7F, 0x31, 0x78]));
        assert!(!is_response_pending(&[0x31, 0x01], &[0x7F, 0x22, 0x78]));
        assert!(!is_response_pending(&[0x31], &[0x7F, 0x31, 0x22]));
        assert!(!is_response_pending(&[0x31], &[0x7F, 0x31]));
        assert!(!is_response_pending(&[], &[0x7F, 0x31, 0x78]));
    }

    #[test]
    fn answers_tells_leftovers_from_replies() {
        for (req, resp) in [
            (&[0x22, 0xF1, 0x90][..], &[0x62, 0xF1, 0x90, 1][..]),
            (&[0x22, 0xF1, 0x90], &[0x7F, 0x22, 0x31]),
            (&[0x22, 0x10, 0, 0x20, 0], &[0x62, 0x20, 0, 1]), // first one left out
            (&[0x01, 0x0C, 0x0D], &[0x41, 0x0D, 1]),
            (&[0x19, 0x02, 0xFF], &[0x59, 0x02, 0xFF]),
            (&[0x3E, 0x00], &[0x7E]),
            (&[0x31, 0x01, 0xFF, 0], &[0x71, 0x01, 0xFF, 0]),
            (&[0x36, 0x01, 9], &[0x76]), // KWP: no counter echoed
            (&[0x22, 0xF1, 0x90], &[0x7F, 0x22]), // malformed: the client says so
            (&[0xC1], &[0x12]),          // no rule for this id
        ] {
            assert!(answers(req, resp), "{req:02X?} {resp:02X?}");
        }
        for (req, resp) in [
            (&[0x22, 0xF1, 0x90][..], &[0x62, 0xF1, 0x87, 1][..]),
            (&[0x22, 0xF1, 0x90], &[0x7E, 0x00]),
            (&[0x22, 0xF1, 0x90], &[0x7F, 0x10, 0x78]),
            (&[0x2E, 0xF1, 0x99, 1], &[0x6E, 0xF1, 0x98]),
            (&[0x01, 0x0C], &[0x41, 0x0D, 1]),
            (&[0x21, 0x02], &[0x61, 0x01]),
            (&[0x22, 0xF1, 0x90], &[]),
        ] {
            assert!(!answers(req, resp), "{req:02X?} {resp:02X?}");
        }
    }

    #[test]
    fn wrong_service_id_is_protocol_error() {
        assert!(matches!(
            check_response(0x22, &[0x50, 0x01]),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn nrc_table_matches_iso14229_additions() {
        // Codes udsoncan names that the original OpenTune table omitted.
        assert_eq!(nrc_name(0x26), "failurePreventsExecutionOfRequestedAction");
        assert_eq!(nrc_name(0x34), "authenticationRequired");
        assert_eq!(nrc_name(0x83), "engineIsRunning");
        assert_eq!(nrc_name(0x92), "voltageTooHigh");
        assert_eq!(nrc_name(0x93), "voltageTooLow");
        assert_eq!(nrc_name(0x94), "resourceTemporarilyNotAvailable");
        // Still named from before.
        assert_eq!(nrc_name(0x31), "requestOutOfRange");
        // ISO-reserved / vendor codes remain unnamed.
        assert_eq!(nrc_name(0x99), "unknown");
        assert_eq!(nrc_name(0x00), "unknown");
    }
}
