# Session recording and replay

Record what OpenTune exchanges with a car, take the file home, and use it as if
the car were connected. Each car visit then works as a regression test. How to
use it, with a list for a car visit, is in
[`guide/46-session-recording.md`](../guide/46-session-recording.md).

```sh
opentune obd info --driver openport2 --port /dev/ttyACM0 --record visit.otrec
opentune recording info visit.otrec
opentune obd info --driver replay --port visit.otrec
opentune recording sanitize visit.otrec shareable.otrec
```

Status: tested against the simulators (`vcar`, `udssim`, the TP2.0 engine and
the Subaru SSM module) and with one capture from a real car that was converted
from saved output. **No session has been recorded in a car with it yet.**

## Design

- One crate, `opentune-driver-replay`, on seams that were there already. The
  `Registry` can wrap every driver it makes; the wrapper passes each call
  through and notes it. So any driver can be recorded, and `replay` is a driver
  like any other. The simulators are what the tests record from.
- Recording is at the request/response level (`DiagTransport`), after ISO-TP or
  TP2.0 has been taken apart. A bus capture adds the raw CAN frames. The frames
  *behind* a request are not recorded, because no driver reports them.
- The driver's thread formats a line and hands it to a writer thread, so the
  disk cannot slow the bus. If the disk falls 65,536 records behind, records
  are dropped and a gap says how many.
- A write error ends the recording with a message ("the disk is full"). The
  connection to the car carries on.
- Existing trace formats stay as they are: the simulator's in-memory trace, the
  flash transcript and the candump log serve other purposes.

## What replay answers

1. The **link** must match: transport (ISO-TP, TP2.0, K-line, DoIP), the
   module's addresses and the bus (HS/MS).
2. Then the **request** must match byte for byte. The order does not matter.
3. A request that was recorded several times gets its answers in recorded order
   and then starts over (`--opt repeat=stop`: it fails instead). Answers from
   the diagnostic session the caller is in go first.
4. A read of a dynamic identifier (UDS `2C`, fast logging) also needs the same
   definition as in the recording.
5. Timeouts, refusals and adapter errors come back as they were.
6. Anything else fails with `not in this recording: …`. Nothing is made up.
   Many reads show a module that gives an error as absent, so both programs also
   list what was missing: the CLI at the end, the native app in a message.

The position in a file is shared by every connection to it in one process,
because apps open the driver again for each module.

`--opt timing=recorded` takes as long as the car did, up to a minute per
request; `fast` answers at once and is the default in the CLI. The native app
starts at the car's speed.

### Read-only

`replay` passes only requests on the shared read-only list
(`opentune_core::protocol::readonly`), less programming sessions and security
access, plus `2C`. Every write, clear, coding, adaptation, actuator and flash
request is refused, also when the recording holds an answer to it. The write
confirmation and backup rules are not involved: nothing gets that far.

## Privacy

A recording can hold the **VIN and serial numbers**. The file is readable by its
owner only (on Linux and macOS), `*.otrec` is git-ignored, and both programs say
so when recording starts. The port name and the adapter's serial number are
never written.

**Security access is never recorded.** Services `27`, `29` and `84` leave a
`gap` record without their contents. The same holds for another tester's
messages seen in a bus capture, as far as they can be told apart (ISO-TP on
diagnostic ids, and TP2.0 channels whose setup was captured).

`opentune recording sanitize IN OUT` writes a copy in which

- every VIN is replaced: in its own fields, as text anywhere else, and spread
  over CAN frames. Manufacturer and model stay, and a valid check digit stays
  valid;
- the known serial number fields are replaced (`F18C`, `F17C`, `F198`,
  `F15A`–`F15C`, KWP `1A 98`/`1A 9A`, the workshop code in VW's `1A 9B`), with
  every copy of their contents;
- block reads and the time of the visit are taken out.

The same number always gets the same replacement, and lengths and checksums stay
right, so the copy replays. The command lists what it changed and points out
text that looks like another number. **It cannot find everything**: a number in
packed digits or in a maker's own field stays. Look through the file before you
share it.

## The file

JSON Lines, extension `.otrec`. The first line of each run is a header; a file
can hold several runs.

```json
{"opentune_recording":1,"app":"opentune 1.0.0","started_unix_ms":1797508800000}
{"k":"open","t":1200,"c":1,"drv":"vcar","link":{"via":"isotp","tx":2016,"rx":2024}}
{"k":"x","t":5300,"c":1,"q":"22F187","a":"62F18754455354","to":1000,"d":1840}
{"k":"gap","t":9100,"c":1,"why":"a security-access exchange"}
{"k":"end","t":9900}
```

`t` is the time since the run started and `d` how long it took, both in
microseconds. `c` is the connection, `to` the timeout in milliseconds, `e` an
error in place of `a`. Bytes are hex.

| `k` | Record |
|---|---|
| `open`, `close` | a connection with its driver, transport and addresses |
| `x` | a request with its answer or error |
| `late` | an answer that came after its request had timed out (information only) |
| `gap` | something was left out, and why |
| `id`, `mem`, `volt` | the driver's own identity read, block read (4 KiB at most) and battery reading |
| `kline` | a raw K-line burst (Subaru SSM) |
| `mon`, `f` | a bus capture and its CAN frames |
| `end` | the recording was stopped properly |

Reading is tolerant: a last line that was cut off is dropped, a damaged line is
skipped and counted, and an unknown `k` is ignored. A header with a higher
version number is refused. `--record` on an existing recording adds a run.
It refuses any other file, and a sanitized recording.

## Limits

- Requests over 256 bytes and block writes leave only a gap.
- Late answers are seen on ISO-TP only. TP2.0, the ELM327 and K-line drivers do
  not report them.
- `KLineRaw` replay covers Subaru SSM reads. KWP2000 on K-line works at the
  request level.
- A capture replays its frames, but does not feed requests from them.
- In the native app, a KWP2000 module of a recording is taken to be on TP2.0. To
  replay a K-line session, use the CLI with `--kline-addr`.

## Tests

`crates/drivers/replay/tests/session.rs` records from the simulators and compares
the replay; `crates/opentune-cli/tests/recording.rs` does the same with whole
commands. `tests/fixtures/golf-edc16u34-idle.otrec` holds the identity and
measuring blocks 1–20 of a real EDC16U34 engine at idle. It was converted from
saved output, so it has no timing and no answer to the session start; replay
says so.

To add a car visit as a test: sanitize it, look through it, put it next to that
fixture and write down what the commands should give.
