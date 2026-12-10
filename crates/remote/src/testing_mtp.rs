//! A fake phone for tests (#292): devices and their files in memory, behind the same
//! [`Portable`] trait the WPD backend implements, so everything above it is tested without a
//! phone.

#![expect(missing_docs, reason = "test support: a failure should stop the test")]

use std::collections::BTreeMap;
use std::io::Write;
use std::time::SystemTime;

use parking_lot::Mutex;

use crate::error::{RemoteError, RemoteResult};
use crate::hub::TransferSink;
use crate::mtp::{Device, Object, Portable, segments};

/// A file or folder on a fake device.
#[derive(Clone, Debug)]
pub enum Node {
    File(Vec<u8>),
    Folder(BTreeMap<String, Self>),
}

impl Node {
    /// A folder holding `items`.
    pub fn folder<const N: usize>(items: [(&str, Self); N]) -> Self {
        Self::Folder(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    /// A file holding `bytes`.
    pub fn file(bytes: &[u8]) -> Self {
        Self::File(bytes.to_vec())
    }

    fn at(&self, path: &str) -> Option<&Self> {
        let mut node = self;
        for name in segments(path) {
            match node {
                Self::Folder(items) => node = items.get(name)?,
                Self::File(_) => return None,
            }
        }
        Some(node)
    }

    fn at_mut(&mut self, path: &str) -> Option<&mut Self> {
        let mut node = self;
        for name in segments(path) {
            match node {
                Self::Folder(items) => node = items.get_mut(name)?,
                Self::File(_) => return None,
            }
        }
        Some(node)
    }

    fn object(name: &str, node: &Self) -> Object {
        Object {
            name: name.to_owned(),
            is_folder: matches!(node, Self::Folder(_)),
            size: match node {
                Self::File(bytes) => bytes.len() as u64,
                Self::Folder(_) => 0,
            },
            modified: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)),
        }
    }
}

/// `/a/b/c` -> (`c`, `/a/b`).
fn split(path: &str) -> RemoteResult<(String, String)> {
    let names = segments(path);
    let (name, up) = names.split_last().ok_or(RemoteError::NotFound)?;
    Ok(((*name).to_owned(), format!("/{}", up.join("/"))))
}

/// Fake devices: plug them in and out, lock their screens.
#[derive(Default)]
pub struct FakeDevices {
    devices: Mutex<Vec<(Device, Node, bool)>>,
}

impl FakeDevices {
    /// Connects a device named `name` with key `key` holding `root` (its storages).
    pub fn plug(&self, key: &str, name: &str, root: Node) {
        self.devices.lock().push((
            Device {
                key: key.to_owned(),
                name: name.to_owned(),
            },
            root,
            false,
        ));
    }

    /// Disconnects the device `key`.
    pub fn unplug(&self, key: &str) {
        self.devices.lock().retain(|(d, _, _)| d.key != key);
    }

    /// Locks or unlocks the device's screen (locked devices refuse access).
    pub fn set_locked(&self, key: &str, locked: bool) {
        for (d, _, l) in self.devices.lock().iter_mut() {
            if d.key == key {
                *l = locked;
            }
        }
    }

    fn change<T>(
        &self,
        key: &str,
        f: impl FnOnce(&mut Node) -> RemoteResult<T>,
    ) -> RemoteResult<T> {
        let mut devices = self.devices.lock();
        let (_, root, locked) = devices
            .iter_mut()
            .find(|(d, _, _)| d.key == key)
            .ok_or(RemoteError::DeviceGone)?;
        if *locked {
            return Err(RemoteError::Locked);
        }
        f(root)
    }

    /// Puts `node` at `path`, whose folder exists and which is free.
    fn put(&self, key: &str, path: &str, node: Node) -> RemoteResult<()> {
        self.change(key, |root| {
            let (name, up) = split(path)?;
            match root.at_mut(&up) {
                Some(Node::Folder(items)) if !items.contains_key(&name) => {
                    items.insert(name, node);
                    Ok(())
                }
                Some(Node::Folder(_)) => Err(RemoteError::Exists),
                _ => Err(RemoteError::NotFound),
            }
        })
    }

    fn with<T>(&self, key: &str, f: impl FnOnce(&Node) -> RemoteResult<T>) -> RemoteResult<T> {
        let (root, locked) = self
            .devices
            .lock()
            .iter()
            .find(|(d, _, _)| d.key == key)
            .map(|(_, root, locked)| (root.clone(), *locked))
            .ok_or(RemoteError::DeviceGone)?;
        if locked {
            return Err(RemoteError::Locked);
        }
        f(&root)
    }
}

impl Portable for FakeDevices {
    fn devices(&self) -> RemoteResult<Vec<Device>> {
        Ok(self
            .devices
            .lock()
            .iter()
            .map(|(d, _, _)| d.clone())
            .collect())
    }

    fn list(&self, device: &str, path: &str) -> RemoteResult<Vec<Object>> {
        self.with(device, |root| match root.at(path) {
            Some(Node::Folder(items)) => {
                Ok(items.iter().map(|(k, v)| Node::object(k, v)).collect())
            }
            Some(Node::File(_)) => Err(RemoteError::Server("not a folder".into())),
            None => Err(RemoteError::NotFound),
        })
    }

    fn stat(&self, device: &str, path: &str) -> RemoteResult<Object> {
        self.with(device, |root| {
            let node = root.at(path).ok_or(RemoteError::NotFound)?;
            let name = segments(path).last().copied().unwrap_or_default();
            Ok(Node::object(name, node))
        })
    }

    fn read(
        &self,
        device: &str,
        path: &str,
        out: &mut dyn Write,
        max: u64,
        sink: &dyn TransferSink,
    ) -> RemoteResult<u64> {
        let bytes = self.with(device, |root| match root.at(path) {
            Some(Node::File(bytes)) => Ok(bytes.clone()),
            Some(Node::Folder(_)) => Err(RemoteError::Server("not a file".into())),
            None => Err(RemoteError::NotFound),
        })?;
        let n = bytes.len().min(usize::try_from(max).unwrap_or(usize::MAX));
        for chunk in bytes[..n].chunks(4) {
            if sink.cancelled() {
                return Err(RemoteError::Cancelled);
            }
            out.write_all(chunk)?;
            sink.add_bytes(chunk.len() as u64);
        }
        Ok(n as u64)
    }

    fn mkdir(&self, device: &str, path: &str) -> RemoteResult<()> {
        self.put(device, path, Node::Folder(BTreeMap::new()))
    }

    fn delete(&self, device: &str, path: &str) -> RemoteResult<()> {
        self.change(device, |root| {
            let (name, up) = split(path)?;
            match root.at_mut(&up) {
                Some(Node::Folder(items)) => items.remove(&name).map(drop),
                _ => None,
            }
            .ok_or(RemoteError::NotFound)
        })
    }

    fn rename(&self, device: &str, path: &str, new_name: &str) -> RemoteResult<()> {
        self.change(device, |root| {
            let (name, up) = split(path)?;
            let Some(Node::Folder(items)) = root.at_mut(&up) else {
                return Err(RemoteError::NotFound);
            };
            let node = items.remove(&name).ok_or(RemoteError::NotFound)?;
            items.insert(new_name.to_owned(), node);
            Ok(())
        })
    }

    fn write(
        &self,
        device: &str,
        path: &str,
        reader: &mut dyn std::io::Read,
        len: u64,
        sink: &dyn TransferSink,
    ) -> RemoteResult<()> {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4];
        loop {
            if sink.cancelled() {
                return Err(RemoteError::Cancelled);
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            sink.add_bytes(n as u64);
        }
        if bytes.len() as u64 != len {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        self.put(device, path, Node::File(bytes))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use royexplorer_core::fs::Fs as _;
    use royexplorer_core::remote::RemoteUrl;

    use super::*;
    use crate::hub::{NoProgress, Remotes, RemotesConfig};

    struct NoHttp;

    impl crate::dav::Transport for NoHttp {
        fn send(
            &self,
            _: crate::dav::Request<'_>,
            _: &mut dyn Write,
            _: crate::dav::Progress<'_>,
        ) -> RemoteResult<u16> {
            Err(RemoteError::Server("no http".into()))
        }
    }

    fn phone() -> (Arc<FakeDevices>, Arc<Remotes>) {
        let devices = Arc::new(FakeDevices::default());
        devices.plug(
            "pixel-7-3fa2c1",
            "Pixel 7",
            Node::folder([(
                "Internal shared storage",
                Node::folder([(
                    "DCIM",
                    Node::folder([("IMG_0001.jpg", Node::file(b"jpeg bytes"))]),
                )]),
            )]),
        );
        let remotes = Remotes::new(RemotesConfig {
            known_hosts: None,
            cache_dir: std::env::temp_dir()
                .join(format!("royexplorer-mtp-test-{}", std::process::id())),
            secrets: Arc::new(crate::creds::NoSecrets),
            transport: Arc::new(NoHttp),
            portable: Arc::clone(&devices) as Arc<dyn Portable>,
        });
        (devices, remotes)
    }

    fn url(s: &str) -> RemoteUrl {
        RemoteUrl::from_path(Path::new(s)).unwrap()
    }

    /// Browsing and copying off the phone go through the same calls as any remote location.
    #[test]
    fn a_phone_is_browsed_and_read_like_a_remote_folder() {
        let (_, remotes) = phone();
        assert_eq!(remotes.portable_devices().unwrap()[0].name, "Pixel 7");
        let fs = crate::RoutingFs::new(Arc::new(royexplorer_core::RealFs), Arc::clone(&remotes));
        let root: Vec<String> = fs
            .read_dir(Path::new("mtp://pixel-7-3fa2c1"))
            .unwrap()
            .map(|e| e.unwrap().name.to_string())
            .collect();
        assert_eq!(root, ["Internal shared storage"]);
        let photo = url("mtp://pixel-7-3fa2c1/Internal shared storage/DCIM/IMG_0001.jpg");
        let entry = remotes.stat(&photo).unwrap();
        assert_eq!((entry.size, entry.is_dir_like()), (10, false));
        assert_eq!(remotes.read_head(&photo, 4).unwrap(), b"jpeg");
        let tmp_dir = tempfile::tempdir().unwrap();
        let dest = tmp_dir.path().join("copy.jpg");
        remotes.download_file(&photo, &dest, &NoProgress).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"jpeg bytes");
    }

    /// Files go onto a phone, folders are made, items renamed and deleted; a rename stays in its
    /// folder and never replaces.
    #[test]
    fn a_phone_can_be_changed() {
        let (_, remotes) = phone();
        let dcim = url("mtp://pixel-7-3fa2c1/Internal shared storage/DCIM");
        let photo = dcim.join("IMG_0001.jpg");
        remotes.mkdir(&dcim.join("new")).unwrap();
        assert!(remotes.stat(&dcim.join("new")).unwrap().is_dir_like());
        let mut data: &[u8] = b"hello";
        remotes
            .upload_file(
                Path::new("a"),
                &dcim.join("new/a.txt"),
                &mut data,
                5,
                &NoProgress,
            )
            .unwrap();
        assert_eq!(
            remotes.read_head(&dcim.join("new/a.txt"), 10).unwrap(),
            b"hello"
        );
        // A short file is refused, not kept half-way.
        let mut short: &[u8] = b"hi";
        assert!(
            remotes
                .upload_file(
                    Path::new("b"),
                    &dcim.join("new/b.txt"),
                    &mut short,
                    5,
                    &NoProgress
                )
                .is_err()
        );
        assert!(remotes.stat(&dcim.join("new/b.txt")).is_err());
        remotes.rename(&photo, &dcim.join("b.jpg")).unwrap();
        assert!(remotes.stat(&photo).is_err());
        assert_eq!(remotes.read_head(&dcim.join("b.jpg"), 4).unwrap(), b"jpeg");
        assert!(matches!(
            remotes.rename(&dcim.join("b.jpg"), &dcim.join("new/a.txt")),
            Err(RemoteError::ReadOnly)
        ));
        assert!(matches!(
            remotes.rename(&dcim.join("b.jpg"), &dcim.join("new")),
            Err(RemoteError::Exists)
        ));
        remotes.delete(&dcim.join("new"), &NoProgress).unwrap();
        assert!(remotes.stat(&dcim.join("new/a.txt")).is_err());
        remotes.create_empty(&dcim.join("empty")).unwrap();
        assert_eq!(remotes.stat(&dcim.join("empty")).unwrap().size, 0);
    }

    /// A locked phone and a pulled cable say what happened.
    #[test]
    fn a_locked_or_unplugged_phone_says_so() {
        let (devices, remotes) = phone();
        let root = url("mtp://pixel-7-3fa2c1");
        devices.set_locked("pixel-7-3fa2c1", true);
        assert!(matches!(remotes.list(&root), Err(RemoteError::Locked)));
        devices.set_locked("pixel-7-3fa2c1", false);
        assert!(remotes.list(&root).is_ok());
        devices.unplug("pixel-7-3fa2c1");
        assert!(matches!(remotes.list(&root), Err(RemoteError::DeviceGone)));
        assert!(remotes.portable_devices().unwrap().is_empty());
    }
}
