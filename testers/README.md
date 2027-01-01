# Testing Router CAM on a real machine

Three very small jobs, to find out whether a Onefinity with the **Redline controller** (RTS-X)
does what Router CAM's G-code means. **No file from Router CAM has run on a machine yet, so
yours may be the first.** You don't need SolidCraft or the plugin, only the `.nc` files here.

Do the stages in order. You can stop after any of them: stage 1 or 2 alone is a real help.
**If anything differs from what is written here, stop and tell us. That is a useful result, not
a failed test.**

> You run these at your own risk, and you know your machine better than we do. Stay beside it
> with a hand on the E-Stop. CANCEL on the Run screen is not an emergency stop.
>
> **Onefinity doesn't support this software** and won't help with or warranty problems it causes. If
> your machine is under warranty, consider that before running these files.

| File | What it is | Lowest point | Cutting time |
|---|---|---|---|
| [`test-1-square.nc`](test-1-square.nc) | a 40 × 30 mm pocket, straight moves only | Z −2 mm | about 1 min |
| [`test-2-circle.nc`](test-2-circle.nc) | a 40 mm round pocket, with arcs (`G3`) | Z −2 mm | about 1 min |
| [`test-3-change.nc`](test-3-change.nc) | two shallow pockets with a tool change between them, **in the air only** | Z −1 mm | under 1 min |

All are in millimetres. They stay inside a 100 × 100 mm square to the right of X0 and behind Y0.

## Stage 1: on the screen

Nothing moves. Open each file and look at the 3D view on the **RUN** screen.

- [ ] Each file opens without an error.
- [ ] The path looks like the shape in the table.

The view also draws a box round the whole path and a slanting line from the X0 Y0 corner. The line is
the move to the start, not a cut.

## Stage 2: in the air, no bit, spindle off

**Set up**

1. Write down your present settings for the two items below, so you can put them back.
2. In **CONFIG**, tool settings: set **Tool Change Mode** to **Disabled**.
   *This matters. The files contain `M6`. In the other modes the machine may travel to a tool
   change position, fetch a tool, or go down to the tool setter to measure a bit that isn't there.*
3. In **CONFIG**, spindle settings: set the spindle to **None**, so that it stays off.
4. Take the bit out. Clear the table of clamps, boards and tools.
5. Home the machine.
6. Jog to a place with at least 100 mm free to the right and behind, and **at least 50 mm of
   clear air under the spindle**. Leave at least 20 mm of upward travel too. Zero X, Y and Z there.

**Run `test-1-square.nc`, then `test-2-circle.nc`.** For each, you should see this:

- [ ] The first move is straight **up**, to the top of Z, or none if it is there already.
      **If it goes down, hit the E-Stop.**
- [ ] It comes down to 10 mm above your Z0, then moves sideways to the start.
- [ ] It traces the shape in two layers, rising to 10 mm between them. It never goes lower than 2 mm below Z0.
- [ ] Test 2's circles are smooth and round, with no jerks or odd loops.
- [ ] At the end it goes straight up to the top of Z and stops.

## Stage 3: the tool change, still in the air

**Only for machines that already use Manual tool changes with a tool setter.** RTS-X doesn't allow
Manual mode until a tool setter is configured, so without one, go on to stage 4. Skip this stage too
if your machine has an automatic tool changer: the file asks for T1 and T2, and the machine would
go and fetch them.

**This stage needs a bit in the spindle**, because the machine will go down to the tool setter to
measure it. Any bit you normally measure there will do. Nothing is cut.

1. Leave the spindle on **None**. Fit the bit.
2. Turn your tool setter back on if you had it off, and set **Tool Change Mode** to **Manual**.
3. Measure the bit on the tool setter as you normally do.
4. Zero X and Y where you had them in stage 2, clear of the tool setter. Zero Z again with the **tip of
   the bit at least 50 mm above** the table and everything on it.
5. Check that the way to your **Manual Tool Change Position** and to the tool setter is clear.

Run `test-3-change.nc`. When it asks for a tool, leave the same bit in and carry on. Please note:

- [ ] Does it stop at the first tool (T1), before any cutting?
- [ ] Does it stop again between the left and right pockets (T2)?
- [ ] What does the screen say, and what do you press to carry on?
- [ ] Does it measure the bit each time?
- [ ] After carrying on, does it go to the right place, at the same height as before?

## Stage 4: a shallow cut in scrap

Only if stage 2 went exactly as described.

1. Set **Tool Change Mode** to **Disabled** again and your **spindle** back to its normal setting.
2. Take out any bit left from stage 3. Fix down a flat piece of scrap wood or MDF, at least 12 mm thick and 100 × 100 mm. Larger is
   easier to clamp.
3. Keep clamps outside the 100 × 100 mm square and off the way to it. **The machine travels to the
   start only 10 mm above the board**, from wherever it is parked, so park it near X0 Y0 first.
4. Fit a **1/4 in (6.35 mm) end mill** that is happy at 15,000 rpm. The feed is 900 mm/min and
   each layer is 1 mm deep, which is gentle on purpose.
5. Zero X and Y on the square's front left corner and Z on top of the board.
6. Wear eye and ear protection, and turn on dust collection.

Run `test-1-square.nc`. For `test-2-circle.nc`, zero X and Y on a fresh place: both pockets are in the
middle of their square. Then measure:

- [ ] Test 1: 40.0 mm along X, 30.0 mm along Y, 2.0 mm deep. Its left edge is 30 mm from X0 and
      its front edge 35 mm from Y0. The corners are rounded by the bit.
- [ ] Test 2: 40.0 mm across in both directions, 2.0 mm deep, its middle 50 mm from X0 and Y0.
- [ ] Both floors are flat, with no ridges left standing.

## Afterwards

Put your settings back: Tool Change Mode, tool setter and spindle.

Then [send a test report](https://github.com/berrymat/router-cam/issues/new?template=test-report.yml).
"Stage 1 done, all fine" is worth sending. If something went wrong, the line number shown on the
Run screen and a photo or a short video help most.

---

The `.sc` files are the SolidCraft designs the G-code came from, and
[`make-tester-files.sh`](make-tester-files.sh) rebuilds all of it.
