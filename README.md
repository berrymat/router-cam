# Router CAM

CAM for CNC routers inside [SolidCraft](https://solidcraft.io): draw the part, describe the cuts,
check them, and write the G-code without leaving the design.

![A sign's job with its toolpath in SolidCraft](docs/router-cam.jpg)

> **Not yet run on a real machine.** The G-code has been checked in simulation and opened in
> RealTime CNC's RTS-X, but it has not cut anything. Check every program yourself, and make the
> first run a cut in the air.

## Testers wanted

Do you have a Onefinity with the Redline controller? [Three small test files](testers/README.md)
would show whether the G-code does on a machine what it does in simulation. You don't need
SolidCraft, and the first stages use no bit and cut nothing.

## What it does

- **Cuts**: profiles with tabs, pockets, drilling, facing, chamfers, engraving, V-carving,
  V-carve inlays, and 3D reliefs from one or both sides.
- **Parts from bodies**: lays flat panels from a 3D model out on sheets and cuts them, with fit
  clearance and dogbone or T-bone corners.
- **Tools**: a library of your own, and import from a CarveCo `.tdb` tool database.
- **A check before every write**: the program is read back and refused if, for example, a rapid
  move goes below the safe height or a cut leaves the stock.
- The job is saved in the design, so it can be undone and travels with the file.

## Which machines

It writes G-code for the **Onefinity Redline** controller (RealTime CNC), for the Gen 2 Elite
Woodworker, Journeyman and Foreman, or a machine with your own travel. Other controllers are not
supported. This is an independent project: Onefinity, RealTime CNC and CarveCo did not make it
and do not endorse it.

## Install

You need SolidCraft 0.66.0 or newer on the desktop.

1. Download `router-cam.zip` from this repository's latest release.
2. In SolidCraft open **Preferences > Plugins**, choose **Install plugin…** and pick the file.
3. Choose the folder for your G-code. The plugin can read and write there and nowhere else, and
   it has no network access.

Then press **CAM** at the end of the Model tab. The [user guide](docs/guide/user-guide.md) goes
from a drawing to G-code step by step; [the details](docs/details.md) explain each operation.

## Not confirmed against the machine

- No file has been run on a controller. Arcs (`G2`/`G3`) can be switched off under **Stock**.
- The tool-change sequence, with and without a tool changer, follows published documents and has
  not been tried. By default each tool gets a file of its own.
- The machines' travel comes from published figures, not from measurements.

## Build

You need Rust with the `wasm32-unknown-unknown` target, `wasm-tools`, and `solidcraft-cli` on your
`PATH`.

```bash
./build.sh
```

It runs all the tests and writes `dist/router-cam.zip`.

## Licence

[MIT](LICENSE). The libraries built into the plugin are listed in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
