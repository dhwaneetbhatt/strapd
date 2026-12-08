use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::PermissionsExt,
};

use strapd_core::sanitize::{Escape, Selection, VaultView, detokenize, tokenize};

use crate::store::{Store, Writer, install_lock};

#[test]
fn encrypted_session_reloads_values_literals_and_rejects_tampering() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("sessions");
    let store = Store::new(directory.clone(), &[7; 32]).unwrap();
    let (mut vault, log) = store.load("fixture").unwrap();
    let text = "password=FixturePass418\n[PASSWORD_9]";
    let initial = vault.clone();
    assert_eq!(
        tokenize(text, Selection::ALL, &mut vault).unwrap(),
        "password=[PASSWORD_1]\n[PASSWORD_9]"
    );
    {
        let mut writer = Writer::new().unwrap();
        writer
            .append(log.clone(), vault.encode_delta(&initial).unwrap())
            .unwrap();
        writer.finish().unwrap();
    }
    drop(log);
    let path = fs::read_dir(&directory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        !fs::read(&path)
            .unwrap()
            .windows("FixturePass418".len())
            .any(|bytes| bytes == b"FixturePass418")
    );

    let complete = fs::metadata(&path).unwrap().len();
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&[44, 0, 0])
        .unwrap();
    let (mut reopened, log) = store.load("fixture").unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), complete);
    assert_eq!(reopened, vault);
    assert_eq!(
        tokenize("Use FixturePass418", Selection::ALL, &mut reopened).unwrap(),
        "Use [PASSWORD_1]"
    );
    let bytes = reopened.to_bytes().unwrap();
    let view = VaultView::new(&bytes).unwrap();
    assert_eq!(
        detokenize(
            "[PASSWORD_1] [PASSWORD_9]",
            &view,
            Selection::ALL,
            Escape::None
        ),
        "FixturePass418 [PASSWORD_9]"
    );
    drop(log);

    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    file.seek(SeekFrom::End(-1)).unwrap();
    let mut byte = [0];
    file.read_exact(&mut byte).unwrap();
    file.seek(SeekFrom::End(-1)).unwrap();
    file.write_all(&[byte[0] ^ 1]).unwrap();
    assert!(matches!(
        store.load("fixture"),
        Err("vault record authentication failed")
    ));
    file.seek(SeekFrom::Start(20)).unwrap();
    file.write_all(&[99, 0, 0, 0]).unwrap();
    assert!(matches!(
        store.load("fixture"),
        Err("vault frame authentication failed")
    ));
    assert_eq!(file.metadata().unwrap().len(), complete);
    file.set_len(0).unwrap();
    assert!(matches!(store.load("fixture"), Err("invalid vault header")));
    assert_eq!(file.metadata().unwrap().len(), 0);
}

#[test]
fn finishing_the_writer_reports_a_failed_queued_save() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("sessions");
    let store = Store::new(directory.clone(), &[7; 32]).unwrap();
    let (_, log) = store.load("fixture").unwrap();
    log.lock().unwrap().file = OpenOptions::new()
        .read(true)
        .open(directory.join(super::session_name("fixture")))
        .unwrap();
    let mut writer = Writer::new().unwrap();
    writer.append(log, vec![0; 4]).unwrap();
    assert!(writer.finish().is_err());
}

#[test]
fn concurrent_install_lock_waits_for_first_gateway() {
    use std::{sync::mpsc, thread, time::Duration};

    let directory = tempfile::tempdir().unwrap();
    let first = install_lock(directory.path()).unwrap();
    let path = directory.path().to_owned();
    let (started, starting) = mpsc::channel();
    let (done, waiting) = mpsc::channel();
    let second = thread::spawn(move || {
        started.send(()).unwrap();
        done.send(install_lock(&path).map(drop)).unwrap();
    });
    starting.recv().unwrap();
    assert_eq!(
        waiting.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    drop(first);
    assert_eq!(
        waiting.recv_timeout(Duration::from_secs(2)).unwrap(),
        Ok(())
    );
    second.join().unwrap();
}

#[test]
fn pruning_removes_expired_unlocked_sessions_only() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("sessions");
    let store = Store::new(directory.clone(), &[7; 32]).unwrap();
    let (unused, active) = store.load("active").unwrap();
    let (other, inactive) = store.load("inactive").unwrap();
    assert_eq!(unused, other);
    drop(inactive);
    let expired = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 60 * 60);
    for file in fs::read_dir(&directory).unwrap() {
        OpenOptions::new()
            .write(true)
            .open(file.unwrap().path())
            .unwrap()
            .set_modified(expired)
            .unwrap();
    }
    assert_eq!(store.prune().unwrap(), 1);
    let inherited = active.lock().unwrap().file.try_clone().unwrap();
    drop(active);
    assert_eq!(store.prune().unwrap(), 1);
    drop(inherited);
    assert_eq!(fs::read_dir(directory).unwrap().count(), 0);
}
