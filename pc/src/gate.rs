//! Pauses measuring while no tablet is watching.
use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

#[derive(Clone, Default)]
pub struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    pub fn set(&self, open: bool) {
        *self.0 .0.lock().unwrap() = open;
        self.0 .1.notify_all();
    }

    pub fn is_open(&self) -> bool {
        *self.0 .0.lock().unwrap()
    }

    /// Waits until someone is watching.
    pub fn wait(&self) {
        let open = self.0 .0.lock().unwrap();
        drop(self.0 .1.wait_while(open, |o| !*o).unwrap());
    }

    /// Rests between measurements and only goes on when someone is watching.
    pub fn pause(&self, time: Duration) {
        std::thread::sleep(time);
        self.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_until_opened() {
        let g = Gate::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let g2 = g.clone();
        std::thread::spawn(move || {
            g2.wait();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        g.set(true);
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
    }
}
