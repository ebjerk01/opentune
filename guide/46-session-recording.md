# Record a car session

Record what the app reads from a car and play it back later, without the car.
A recording works as a cable: Auto-scan, Dashboard, Live log, the measuring
blocks and the other reading panels get the answers the car gave.

## Record

1. Press the **record button** (●) next to **Auto-detect**. You can do this
   before or after **Connect**.
2. Read what you want to have at home. **A recording only holds what was asked**,
   so open every panel you may want later.
3. Press **Recording** to stop. The message shows where the file is.

If the disk is full, recording stops with a message and keeps what it has. The
connection to the car is not affected.

On the command line, add `--record visit.otrec` to any command. The same file can
be used for the whole visit; each command adds to it.

## Play back

1. Open the cable list and choose **Open a recording…**.
2. Press **Connect**. The link shows the file's name.
3. Turn off **At the car's own speed** in the cable list to get answers at once.

On the command line: `--driver replay --port visit.otrec`.

- *not in this recording* means that this was not asked in the car.
- Playing back is **read-only**. Clearing codes, coding, actuator tests and
  flashing are refused.

## Privacy

**A recording can hold the VIN and serial numbers. Keep it to yourself.**
Security-access exchanges are left out. To share one, first make a clean copy:

    opentune recording sanitize visit.otrec shareable.otrec

It lists what it replaced. It cannot find everything, so look through the copy
before you share it.

## A car visit, in order

Every command below only reads. Put your adapter in place of
`--driver openport2 --port PORT`. Run them from the OpenTune folder, so the
module list is found. Connect a battery charger, and do not press or run
anything that clears codes.

The TP2.0 modules (gearbox, ABS, Haldex, and the Golf's engine) need a raw-CAN
adapter or the OpenPort 2.0. An ELM327 can only do steps 2 and 4 of the Passat
list.

### Passat CC 4Motion (EDC17 engine, DQ250 gearbox, Haldex Gen4)

**Ignition on, engine off**

1. Every module, with identity and fault codes:
   `opentune autoscan --modules packs/vag-modules/modules/vag-pq-tp20.json --timeout-ms 2000 --driver openport2 --port PORT --record passat.otrec`
2. Engine:
   `opentune obd info --driver openport2 --port PORT --record passat.otrec`,
   then the same with `obd readiness`, `obd dtcs` and `obd supported`.
3. Gearbox and Haldex:
   `opentune dsg identify --driver openport2 --port PORT --record passat.otrec`,
   then `dsg dtcs`,
   `dsg groups 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20` and
   `haldex gen4 --groups 1,2,3,4,5,6,7,8,10,11,12,13,14`.

**Engine idling, parked**

4. Live data for one minute:
   `opentune obd read --duration 60 --rounds 0 --driver openport2 --port PORT --record passat.otrec`.
   Press the accelerator lightly twice.
5. `dsg groups …` and `haldex gen4 …` from step 3 again.
6. The bus for 30 seconds:
   `opentune candump --duration 30 --out passat.log --driver openport2 --port PORT --record passat.otrec`

### Golf (EDC16U34 engine)

**Ignition on, engine off**

1. The engine, all documented measuring blocks:
   `opentune obd engine --groups 1,2,3,4,5,6,7,8,9,10,11,12,13,15,16,17,18,20,21,22,23,25 --driver openport2 --port PORT --record golf.otrec`
2. Every module: the `autoscan` command of the Passat list, with
   `--record golf.otrec`.

**Engine idling, parked**

3. Step 1 again, three times: cold, after five minutes and warm.
4. Step 1 with `--groups 1,3,10,11,13,15,20` while a second person holds
   2000 rpm.
5. The bus for 30 seconds, as step 6 of the Passat list.

An earlier capture of this engine has neither timing nor the answer to the
session start. This one will have both.

### Before you leave the car

- `opentune recording info passat.otrec` must list every module you read, and
  no damaged lines. A module with only *without an answer* was not reached: write
  that down, and try the step once more.
- Copy the file to a second place.
- Write down the date, the mileage and anything the dash showed.
