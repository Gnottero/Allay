//! Stand-ins for `wl-copy`, `xdg-open`, `systemd-run`, `systemctl`, `rofi` and
//! `zenity`. Most write down what they are given.

use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::thread::sleep;
use std::time::{Duration, Instant};

use tempfile::TempDir;

pub struct Tools(TempDir);

impl Tools {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let at = dir.path().display();
        // Renamed into place, so that a half written record is never read.
        let copy = format!(
            "#!/bin/sh\necho \"$@\" > '{at}/copy-args'\ncat > '{at}/new'\nmv '{at}/new' '{at}/copied'\n"
        );
        let open = format!("#!/bin/sh\necho \"$@\" >> '{at}/opened'\n");
        // Notes its options and what it was to run, then runs that.
        let scope = format!(
            "#!/bin/sh\necho \"$@\" >> '{at}/scoped'\n\
             while [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n"
        );
        // Says what `answer` was given for the question, using no other program.
        let systemctl = format!(
            "#!/bin/sh\ncase \"$*\" in\n\
             *is-enabled*) f=enabled ;;\n*show-environment*) f=environment ;;\n\
             *show*) f=state ;;\n*graphical-session*) f=session ;;\n*) f=firewalls ;;\nesac\n\
             [ -f '{at}/systemctl-'$f ] || exit 0\n\
             while IFS= read -r line; do echo \"$line\"; done < '{at}/systemctl-'$f\n"
        );
        // Chooses what `choose` said, or else is closed as with Escape.
        let launcher = |name| {
            format!(
                "#!/bin/sh\necho {name} > '{at}/launcher'\ncat > '{at}/offered'\n\
                 cat '{at}/choice' 2>/dev/null\n"
            )
        };
        let scripts = [
            ("wl-copy", copy),
            ("xdg-open", open),
            ("systemd-run", scope),
            ("systemctl", systemctl),
            ("rofi", launcher("rofi")),
            ("zenity", launcher("zenity")),
        ];
        for (name, script) in scripts {
            let path = dir.path().join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        }
        Self(dir)
    }

    /// Makes the launcher hand back `entry`, or several, one per line.
    pub fn choose(&self, entry: &str) {
        fs::write(self.0.path().join("choice"), format!("{entry}\n")).unwrap();
    }

    /// Makes `systemctl` answer `text` to the question called `name`.
    pub fn answer(&self, name: &str, text: &str) {
        let path = self.0.path().join(format!("systemctl-{name}"));
        fs::write(path, format!("{text}\n")).unwrap();
    }

    /// Adds a `firewall-cmd` that says yes or no to every query.
    pub fn firewalld(&self, open: bool) {
        let path = self.0.path().join("firewall-cmd");
        let status = i32::from(!open);
        fs::write(&path, format!("#!/bin/sh\nexit {status}\n")).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    }

    pub fn remove(&self, name: &str) {
        fs::remove_file(self.0.path().join(name)).unwrap();
    }

    /// A `PATH` with nothing else on it.
    pub fn only(&self) -> OsString {
        self.0.path().into()
    }

    /// A `PATH` on which these come first.
    pub fn path(&self) -> OsString {
        let mut path = OsString::from(self.0.path());
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        path
    }

    /// What was recorded under `name`, if anything.
    pub fn record(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.0.path().join(name)).ok()
    }

    /// Waits for the record and takes it away.
    pub fn take(&self, name: &str) -> String {
        let started = Instant::now();
        loop {
            // Appended records are whole once they end with a new line.
            let found = self
                .record(name)
                .filter(|record| !["opened", "scoped"].contains(&name) || record.ends_with('\n'));
            if let Some(record) = found {
                fs::remove_file(self.0.path().join(name)).unwrap();
                return record;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "no {name}");
            sleep(Duration::from_millis(20));
        }
    }
}
