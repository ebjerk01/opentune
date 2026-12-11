# Guided tasks

Step-by-step help for common jobs on files, for anyone who is not a tuning
expert. This panel is in the **native app** (the 1.0 beta), in the
**Calibration** section of the sidebar. Every task works **offline**: nothing is
sent to a car, no file is changed, and each step says in plain words what it
checked.

Pick a task. Each one has four steps; a step you have finished can be opened
again from the step bar, and changing an earlier choice clears the later steps.
**Copy summary** puts the result on the clipboard as Markdown.

## Check a .bin before you flash

1. **Choose the file**: the dump open in the Flash view, or any file.
   Optionally type the part or software number from your ECU's label (or read
   from the car): the check then says whether the file matches it. Spaces, dots
   and dashes do not matter.
2. **Identify**: the ECU family and how sure OpenTune is, the part and software
   numbers found in the file, a matching definition and vehicle-catalog entry.
3. **Checksums**: every checksum block of the family's algorithm, stored against
   computed. OpenTune checks only with algorithms that are validated; when none
   is known for the file it says so instead of guessing.
4. **Verdict**: *Not ready to flash*, *Check the points below* or *No problems
   found*, with every finding.

The checks cannot prove that a file is right for your car. Keep your own
untouched backup of the ECU before writing anything. To correct checksums, use
the **Flash** view's checksum panel; see [Checksums](#/guide/03-checksums).

## Compare stock vs tuned

1. **Choose the files**: the original (stock) file and the modified one.
2. **Definition**: both files are identified, so you see at once when they have
   different sizes or software versions. The definition that matches the stock
   file is suggested; you can pick another one, or none (then only changed byte
   ranges are compared).
3. **Changes**: changed bytes and regions, and the changed maps with the number
   of cells and the largest change in real units. **Show in Flash** opens the
   tuned file on that map.
4. **What it means**: how many maps changed, changes outside every known map
   (often checksums or identity areas), and a warning when the tuned file's
   checksums do not match.

The full side-by-side view is [Compare](#/guide/15-compare).

## Import a definition

1. **Choose the file**: a TunerPro **XDF** or an ASAM **A2L**. An A2L uses CPU
   addresses: enter the CPU address where the flash starts, and it is
   subtracted from every map address.
2. **Preview**: how many maps were read, the import notes, and the first maps
   with their size and address.
3. **Fit check**: whether every map lies inside the dump open in the Flash view.
   Maps that fit are necessary, not proof that the definition belongs to this
   software. No dump open? **Open a dump…** and come back.
4. **Add**: **Add to this session** makes the definition available in the Flash
   and Maps views for this session. Nothing is written to disk; saving a
   project keeps its maps. See [Maps](#/guide/14-maps).

## Check my car

The read-only check of a car over an adapter is its own panel; see
[Check my car](#/guide/42-check-my-car). On Bench builds the Guided tasks panel
links to it.
