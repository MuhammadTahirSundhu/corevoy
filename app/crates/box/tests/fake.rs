//! The promises of `Spaces`, checked with the fake.
#![cfg(all(feature = "fake", windows))]
#![allow(clippy::unwrap_used)]
use ps_box::FakeSpaces;
use ps_core::{peer::StreamFrame, traits::*, types::*};
use ps_files::{FileMeta, Manifest};
use std::time::Duration;

fn spec(id: u8, argv: &[&str]) -> JobSpec {
    JobSpec { id: JobId(format!("{id:032x}")), name: "t".into(), kind: JobKind::Command, need: Power::default(), argv: argv.iter().map(|s| s.to_string()).collect(),
        env: vec![("PS_X".into(), "one two".into())], cwd: String::new(), project: None, interactive: false, tool: None, ports: vec![] }
}
async fn all(mut p: Proc) -> (Vec<u8>, Option<JobState>, Option<i32>) {
    let (mut out, mut st, mut code) = (vec![], None, None);
    while let Some(f) = tokio::time::timeout(Duration::from_secs(30), p.output.recv()).await.unwrap() {
        match f { StreamFrame::Out(b) | StreamFrame::Err(b) => out.extend(b), StreamFrame::State(s) => st = Some(s), StreamFrame::Exit(c) => code = Some(c), _ => {} }
    }
    (out, st, code)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_whole_way_of_a_job() {
    let d = tempfile::tempdir().unwrap();
    let (s, u) = (FakeSpaces::open(d.path()).await.unwrap(), PeerId("ab".repeat(32)));
    let l = SpaceLimits { power: Power { threads: 2, ram_mib: 512, vram_mib: 0, disk_mib: 1024 }, weight: 5, internet: true };
    assert!(matches!(s.missing_blobs(&u, &[]).await, Err(PsError::NotFound(_))));
    s.ensure(&u, &l).await.unwrap();
    let data = b"hello".to_vec();
    let h = *blake3::hash(&data).as_bytes();
    assert_eq!(s.missing_blobs(&u, &[h]).await.unwrap(), vec![h]);
    assert!(s.put_blob(&u, [1; 32], data.clone()).await.is_err());
    s.put_blob(&u, h, data.clone()).await.unwrap();
    assert!(s.missing_blobs(&u, &[h]).await.unwrap().is_empty());
    let p = ProjectId("c".repeat(32));
    let mut m = Manifest::default();
    m.files.insert("sub/a.txt".into(), FileMeta { hash: h, size: 5, exec: false, mtime: 0 });
    s.place(&u, &p, &m.encode().unwrap()).await.unwrap();

    let mut j = spec(1, &["cmd", "/c", "type a.txt & echo %PS_X%>b.txt & exit 3"]);
    (j.project, j.cwd) = (Some(p.clone()), "sub".into());
    s.start(&u, &j).await.unwrap();
    assert!(s.start(&u, &j).await.is_err());
    let (out, st, code) = all(s.attach(&u, &j.id, 0).await.unwrap()).await;
    assert_eq!((out.as_slice(), st, code), (&b"hello"[..], Some(JobState::Done { exit_code: 3 }), Some(3)));
    assert_eq!(all(s.attach(&u, &j.id, 3).await.unwrap()).await.0, b"lo");
    let after = Manifest::decode(&s.manifest(&u, &p).await.unwrap()).unwrap();
    assert_eq!(after.files.keys().collect::<Vec<_>>(), ["sub/a.txt", "sub/b.txt"]);
    assert_eq!(s.get_blob(&u, after.files["sub/b.txt"].hash).await.unwrap(), b"one two \r\n");
    s.place(&u, &p, &m.encode().unwrap()).await.unwrap();
    assert_eq!(Manifest::decode(&s.manifest(&u, &p).await.unwrap()).unwrap().files.len(), 1);

    // Input, and stopping a program with children.
    let j = spec(2, &["cmd", "/c", "sort"]);
    s.start(&u, &j).await.unwrap();
    let a = s.attach(&u, &j.id, 0).await.unwrap();
    a.input.send(StreamFrame::In(b"b\r\na\r\n".to_vec())).await.unwrap();
    a.input.send(StreamFrame::InEnd).await.unwrap();
    assert_eq!(all(a).await.0, b"a\r\nb\r\n");
    let j = spec(3, &["cmd", "/c", "ping -n 60 127.0.0.1"]);
    s.start(&u, &j).await.unwrap();
    assert_eq!(s.status(&u, &j.id).await.unwrap(), JobState::Running);
    s.stop(&u, &j.id).await.unwrap();
    assert!(matches!(s.status(&u, &j.id).await.unwrap(), JobState::Stopped { .. }));
    let j = spec(4, &["no-such-program-here"]);
    s.start(&u, &j).await.unwrap();
    assert!(matches!(s.status(&u, &j.id).await.unwrap(), JobState::Failed { exit_code: Some(127), .. }));
    assert!(matches!(s.tunnel(&u, &j.id, 80).await, Err(PsError::NotAllowed(_))));

    // A folder without files is made; a link or a file in the way is refused.
    let mut j = spec(5, &["cmd", "/c", "cd"]);
    (j.project, j.cwd) = (Some(p.clone()), "new/deep".into());
    s.start(&u, &j).await.unwrap();
    assert!(String::from_utf8_lossy(&all(s.attach(&u, &j.id, 0).await.unwrap()).await.0).trim_end().ends_with("new\\deep"));
    let new = std::fs::read_dir(d.path()).unwrap().flatten().map(|e| e.path().join("home/projects").join(&p.0)).find(|x| x.is_dir()).unwrap();
    let out = tempfile::tempdir().unwrap();
    assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(new.join("link").as_os_str().to_string_lossy().replace('/', "\\")).arg(out.path()).output().unwrap().status.success());
    for (i, cwd) in ["link/x", "link", "sub/a.txt/x"].into_iter().enumerate() {
        let mut j = spec(6 + i as u8, &["cmd", "/c", "cd"]);
        (j.project, j.cwd) = (Some(p.clone()), cwd.into());
        assert!(matches!(s.start(&u, &j).await, Err(PsError::BadInput(_))), "{cwd}");
    }
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);

    // After a restart: files are there, jobs are not known.
    drop(s);
    let s = FakeSpaces::open(d.path()).await.unwrap();
    assert!(matches!(s.status(&u, &j.id).await, Err(PsError::NotFound(_))));
    assert!(s.missing_blobs(&u, &[h]).await.unwrap().is_empty());
    s.forget(&u, None).await.unwrap();
    s.forget(&u, None).await.unwrap();
    assert!(s.missing_blobs(&u, &[h]).await.is_err());
}
