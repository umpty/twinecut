use std::cell::RefCell;
use std::io;
use std::rc::Rc;

use twinecut_core::model::{Joint, Order, Task};
use twinecut_core::read::{Host, read};
use twinecut_core::wire::Report;

/// Listens for a while, so that a bomb only costs a moment.
struct Memory {
    parts: Vec<Vec<u8>>,
    patience: usize,
}

impl Memory {
    fn less(&mut self, by: usize) -> io::Result<()> {
        self.patience = self
            .patience
            .checked_sub(by)
            .ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(())
    }
}

impl Host for Memory {
    fn fetch(&mut self, part: u32, offset: u64, length: u32) -> io::Result<Vec<u8>> {
        self.less(64)?;
        let part = &self.parts[part as usize];
        let start = usize::try_from(offset).unwrap().min(part.len());
        let end = (start + length as usize).min(part.len());
        Ok(part[start..end].to_vec())
    }

    fn tell(&mut self, _: &Report) -> io::Result<()> {
        self.less(64)
    }

    fn content(&mut self, data: &[u8]) -> io::Result<()> {
        self.less(data.len())
    }
}

pub fn run(parts: Vec<Vec<u8>>, joint: Joint) {
    let sizes: Vec<u64> = parts.iter().map(|part| part.len() as u64).collect();
    for task in [Task::List, Task::All] {
        let host: Rc<RefCell<dyn Host>> = Rc::new(RefCell::new(Memory {
            parts: parts.clone(),
            patience: 16 << 20,
        }));
        let order = Order {
            task,
            password: Some("secret".into()),
            parts: sizes.clone(),
            joint,
            memory: 64 << 20,
        };
        drop(read(&host, order));
    }
}
