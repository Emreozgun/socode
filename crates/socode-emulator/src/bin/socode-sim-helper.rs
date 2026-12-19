//! SOCode's iOS simulator helper: runs the private CoreSimulator and
//! SimulatorKit calls outside the app (decision 5 in task.md). Phase P1 fills
//! in `serve` and `probe`; until then it only prints its usage.

use std::process::ExitCode;

const USAGE: &str = "\
usage: socode-sim-helper <command>

commands:
  serve <udid> <service>   capture the simulator and accept commands on stdin
  probe                    print the Xcode version and any missing private APIs

This helper is started by SOCode; it is not meant to be run by hand.";

fn main() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}
