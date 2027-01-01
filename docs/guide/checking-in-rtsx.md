# Checking the G-code in RTS-X before going to the machine

RTS-X is RealTime CNC's program: the one the Onefinity Redline screen runs.
It also runs on a Mac with no machine attached. There it cannot cut anything,
but it reads a G-code file exactly as the Redline will and draws what it read.
Opening each file there first tells you, at your desk, whether the controller's
own program accepts it.

This page follows on from [section 9 of the sign guide](user-guide.md#9-write-the-g-code)
and uses its two files, `workshop-1-T2.nc` and `workshop-2-T1.nc`. The
screenshots are from RTS-X 1.7.15 on a Mac.

> This check shows that RTS-X reads the file the way it was meant. It does not
> show how the machine will cut it. Nothing here has been run on a machine;
> "At the machine" in the sign guide still applies in full.

## 1. Put the files where RTS-X looks

RTS-X keeps its files in a folder called `gcode` in your home folder. Copy the
`.nc` files there with Finder. A folder inside `gcode` shows up as a folder in
RTS-X, which keeps one job's files together.

## 2. Open RTS-X without a machine

1. Start RTS-X. With nothing plugged in it reports **Controller Not Connected**.
2. Press **Bypass Controller**, then **Yes** when it asks whether to continue.

![RTS-X with no machine attached: Bypass Controller is the red button](img/12-rtsx-bypass.jpg)

## 3. Open a file

1. Press the button with three lines at the top left to show the menu, then
   **FILES**.
2. Pick the folder on the left and the file on the right.
3. Press **OPEN**. RTS-X reads the file and switches to the **RUN** page.

![The FILES page: folders on the left, the files of the chosen folder on the right](img/13-rtsx-files.jpg)

## 4. What to look at

![The RUN page with workshop-1-T2.nc open, seen from the top](img/14-rtsx-run.jpg)

- **It opened, with no message.** None of our files has produced one, so what
  RTS-X shows for a file it cannot read has not been seen; treat any message as
  a reason to stop and find out.
- **File and Info** show the name and the number of lines: 1662 for
  `workshop-1-T2.nc`, 208 for `workshop-2-T1.nc`. A different number means it
  is not the file you just wrote.
- **The listing on the left** starts with the file's own notes: which job and
  file it is, which tool to fit, and that Z0 is the top of the stock. Check the
  tool named there is the one you mean to fit.
- **The drawing on the right** is the path RTS-X worked out. Press **TOP** to
  see it from above: the lettering should read the right way round and sit
  where the job picture (`workshop.svg`) shows it. **ISO** and **FRONT** give
  other views.
- **Elapsed/ETA** is RTS-X's time for the file: 1 min 15 s and 3 min 0 s for
  the two sign files, 4.3 minutes together, the same as the panel's figure for
  this job. The two are worked out differently (RTS-X adds a tenth to the
  cutting time and counts nothing for fast moves; the panel counts the fast
  moves and adds nothing), so on other jobs expect them to differ by up to
  about 15% either way. A much bigger gap is worth a second look at the feeds.

Open each file of the job in turn. Leave **START** alone: there is no machine
to run, and what it does in this state has not been tried.

## 5. What this does and does not tell you

It tells you the Redline's program takes the file as written: the start line,
the notes, the tool change, the lift to the top of travel, the arcs.

It does not tell you:

- how the machine moves: speeds through corners, limits of travel, the tool
  change stop, the spindle. Those need the controller;
- whether the lift at the start and end (`G53 G0 Z0`) is right for your
  machine. With no machine RTS-X draws it as if the top of travel were the top
  of the board;
- whether the cut is a good one. That is what the panel's check, the picture
  and the simulation are for.

## If RTS-X quits

RTS-X 1.7.15 on the Mac closed by itself twice while files were being opened
one straight after another. Each time it had finished reading the file. Start
it again, bypass the controller again, and wait a few seconds between files.

## For the record

All 43 files that the plugin's test designs write (version 0.34.0, from 47 to
16,696 lines) were opened this way. RTS-X accepted every one, and the path it
worked out was compared point by point with our own reading of each file: they
agree. [The details](../details.md) say more.
