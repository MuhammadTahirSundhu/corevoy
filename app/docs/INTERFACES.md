# Functions between the parts

The most important functions that one part offers to the others. It is an overview, shortened by hand: the code is always right. If you change one of these, change this page too.

The parts and the rules are in [ARCHITECTURE.md](ARCHITECTURE.md).

## ps_core

```rust
// trust.rs
pub const D_ROSTER: &str = "ps/roster/1"; pub const D_PASS: &str = "ps/pass/1"; pub const D_CANCEL: &str = "ps/cancel/1";
pub struct Cancel { pub pass: PassId, pub at: Time }               // signed by giver, sharer or a group owner
pub fn peer_id(k: &ed25519_dalek::SigningKey) -> PeerId;
pub fn sign<T: Serialize>(k: &SigningKey, domain: &str, v: &T) -> Signed;
pub fn open<T: DeserializeOwned>(domain: &str, s: &Signed) -> Result<T>;       // checks the signature
/// Holds the newest valid roster per group, passes and cancels. Serializable for the database.
pub struct TrustBook { .. }
impl TrustBook {
  pub fn put_roster(&mut self, s: &Signed, now: Time) -> Result<bool>;   // true = newer, taken. First roster of a group only via trust_group()
  pub fn trust_group(&mut self, s: &Signed, now: Time) -> Result<GroupId>; // after an approved pairing or own creation
  pub fn put_pass(..) -> Result<bool>; pub fn put_cancel(..) -> Result<bool>;
  pub fn access(&self, me: &PeerId, caller: &PeerId, now: Time) -> Result<Access>;
  // Owners change a group only with edit(): Renew, Add, Remove, Restore, SetOwner, Rename. It signs and takes the next version.
  pub fn edit(&mut self, k:&SigningKey, g:&GroupId, e:&Edit, now) -> Result<Signed>; pub fn recover(&mut self, code, g, me, person, pc_name, now) -> Result<Signed>;
  pub fn forget_group(&mut self, g); pub fn keep_own_pass(&mut self, s, me, now) -> Result<bool>; // for the guest himself
  pub fn rosters_for(&self, peer) -> Vec<Signed>; pub fn groups(&self); pub fn pass_list(&self) -> Vec<(&Pass, bool /*cancelled*/)>;
  /// Newest roster and the steps where owners changed: put them in this order, go on after an Err.
  pub fn rosters(&self) -> Vec<Signed>; pub fn passes(&self)..; pub fn cancels(&self)..; pub fn roster(&self, g:&GroupId) -> Option<&Roster>;
}
pub fn new_group(k, name, personal, person, pc_name, recovery:&PeerId, now) -> Signed;
pub fn new_recovery() -> (String /*code, 8 groups of 4, Crockford base32 with check character*/, SigningKey); pub fn recovery_key(code:&str)->Result<SigningKey>;
// policy.rs
pub fn lendable(p: &SharePolicy, now: &HostNow, reserved: &Power) -> (Power, Option<String> /*why not*/);  // Automatic shrinks fast, grows slowly: keep state in AutoLimit
pub struct AutoLimit; impl AutoLimit { pub fn step(&mut self, p:&SharePolicy, now:&HostNow, reserved:&Power, dt: f32) -> (Power, Option<String>) }
pub fn fair_weights(..); pub fn best_pc(need:&Power, pcs:&[(PeerId, Offer)], has_copy:&[PeerId]) -> Option<PeerId>;
pub struct Reservations; impl { pub fn reserve(&mut self, job:&JobId, user:&PeerId, giver:Option<&PeerId>, need:&Power, limit:&Power, person_cap:Option<&Power>, now:Time)->Result<Time>; reserve_guest(job, pass:&Pass, need, limit, giver_cap, now); touch(job, now) /*60 s more*/; confirm(job, now); release(job); expire(now) -> Vec<JobId>; used(); used_by(peer); used_by_guest(giver, guest) }
pub fn default_need(kind: JobKind) -> Power;   // agent 2 threads 3 GB, tests 4/5, render 6/8, model 4/12 (no VRAM: spaces cannot use the graphics card yet), command 2/2
// audit.rs
pub fn seal(prev: &str, e: Entry) -> Entry; pub fn check<'a>(it: impl Iterator<Item=&'a Entry>) -> AuditCheck;
// words.rs
pub fn three_words(shared: &[u8;32]) -> [String;3];   // own list of 2048 simple English words, 33 bits
```

### Rules of the local API

`JobView.start_sent: bool` (core api.rs): the user's own service has sent the start request to a sharer for this job, so something may have run there or files may have come back. Never goes back to false. Missing in JSON = true.

`start_job` with `need: null`: the daemon takes `default_need(kind)`, reduced to what the chosen PC lends (at least 1 thread, 512 MiB RAM); a PC that lends the full size and has room comes first. Decided when the job starts, so a waiting job follows a changed limit; `spec.need` then shows the real size. With a size given: never changed; if nobody lends it, the answer names both numbers.

Changed files that cannot come in (a file is open, the disk is full): the job shows `waiting` with the reason, also though the program has ended (`start_sent` is true). After 10 minutes it is `stopped` with the same reason, and the service still tries once a minute for 7 days; then it becomes `done`. `stop_job` during the waiting gives the changed files up.

Graphics cards cannot be used in spaces yet: `offer.limit.vram_mib`, `offer.free.vram_mib` and `policy.max.vram_mib` are always 0, a job with `need.vram_mib > 0` is refused (`NotReady`), and a job without a size gets none. One switch: `GPU_IN_SPACES` in crates/daemon/src/state.rs. Facts and metrics of the card stay.

`review_files { job, paths, accept } -> ReviewDone { done, failed: Vec<{ path, error }> }`: one answer for 1 to 1,000 waiting files (one save, one log line). A file in `failed` was not changed and still waits; the others are done. After an answer `list_changes` shows a taken file without `needs_review`, and a file left out is no longer in it.

## ps_files

```rust
pub mod path { pub fn check(p:&str)->Result<()>; pub fn needs_review(p:&str, bytes:&[u8])->bool; pub fn secret(p:&str)->bool; pub fn skipped_dir(name:&str)->bool; }
pub struct Manifest { pub files: BTreeMap<String, FileMeta>, pub left_out: BTreeSet<String> /*seen but not listed: not deleted*/ } // encode(), decode(bytes) for other PCs, check()
  pub struct FileMeta { pub hash:[u8;32], pub size:u64, pub exec:bool, pub mtime:u64 }
pub struct Scan { pub manifest: Manifest, pub total_bytes: u64, pub has_env: bool, pub skipped: Vec<String>, pub at: u64 /*for ScanCache::new(&manifest, at)*/, pub no_keys: bool } // with copy_env = false keep ScanCache::from(&scan): a cache from new() is not used there
pub fn scan(root:&Path, copy_env:bool, cache:Option<&ScanCache>) -> Result<Scan>;  // respects .gitignore, limits: 200k files, 2 GB per file, 20 GB all
pub struct BlobStore; impl { open(dir), has, put(bytes)->hash, put_file(path)->hash, get, put_checked(hash,bytes), size, prune(keep) }
/// The content of `base` must be in `blobs` before (put_file when sending), or edits on both sides become conflicts.
/// base = manifest sent, theirs = manifest after the job. Reads local files now, writes through temp file + rename, keeps the old version first.
pub fn apply(root:&Path, base:&Manifest, theirs:&Manifest, blobs:&BlobStore, versions:&Versions, job:&JobId) -> Result<Applied>;
pub struct Applied { pub changes: Vec<FileChange>, pub conflicts: Vec<Conflict>, pub review: Vec<String> } // more than 20 deleted files AND more than 25 % of base: all deletes are in `review`, without an entry in theirs.files
pub struct Versions; impl { open(dir), of(&project) /*give this one to apply, resolve, accept_review*/, list(project), save, restore(id, root), prune(days, max_mb, keep:&BTreeSet<JobId> /*these jobs only by age, never by size*/) }
pub fn resolve(root, conflict, choice, blobs, versions) -> Result<()>;
/// Writes a file from `Applied::review` after the user said yes. None = delete.
pub fn accept_review(root, path, file: Option<&FileMeta>, blobs, versions, job) -> Result<()>;
```

`path`, `Manifest`, `scan` must also compile for Linux (guest uses them).

## ps_metrics

```rust
pub fn facts() -> PcFacts; pub struct Meter; impl Meter { pub fn new()->Self; pub fn read(&mut self)->PcMetrics /*once a second, < 10 ms*/ }
pub fn free_mb(path:&Path)->u64; pub fn idle_secs()->u64 /*owner's keyboard and mouse, Windows only*/; pub struct KeepAwake; /*new(why)*/ // guard: no sleep while alive
pub fn restart_planned()->bool; pub fn check_pc()->SetupCheck;
```

## ps_box

```rust
// The private Ubuntu on Windows, the helper of the system on Linux.
pub struct LocalSpaces; impl LocalSpaces {
  pub async fn install(data:&Path, progress: mpsc::Sender<(String,u8)>)->Result<()>;
  pub async fn remove(data:&Path)->Result<()>;
  pub async fn connect(data:&Path)->Result<Arc<Self>>;
}
impl Spaces for LocalSpaces   // the trait is in ps_core::traits
#[cfg(feature="fake")] pub struct FakeSpaces; // runs argv as a local child process in a temp folder; tests only, never in a release build
```

## ps_net

```rust
#[async_trait] pub trait PeerHandler: Send+Sync { async fn handle(&self, from: PeerId, req: PeerRequest, io: PeerIo); fn known(&self, peer:&PeerId)->bool /*in any roster or pass now*/; fn person(&self)->(String,String); }
pub struct PeerIo; impl { reply, recv_reply(wait), send_live, send_raw, recv_raw(max), recv_blob(&hash,max), send_raw_from, recv_raw_to, into_frames(), frames()->Frames{tx,rx,end}, into_raw()->(writer,reader), join_proc(Proc), join_tunnel(Proc), join_bytes, closed(), finish(), abort() } // drop = normal end, written data still arrives; abort = stop at once
pub struct NetConfig { pub key: SigningKey, pub relay: Relay, pub bind: Option<SocketAddr>, pub discover_local: bool }
impl Net { pub async fn start(cfg, handler:Arc<dyn PeerHandler>)->Result<Arc<Net>>; pub fn me()->PeerId; pub fn my_addr()->Vec<u8>; pub fn remember(&PeerId, addr:Vec<u8>)->Result<()>; pub fn addr_of(&PeerId)->Option<Vec<u8>>;
  pub async fn call(&self, to:&PeerId, req:PeerRequest)->Result<PeerReply>; pub async fn open(&self, to, req)->Result<(PeerReply, PeerIo)>; // PeerReply::Err becomes Err
  pub async fn watch(&self,to)->Result<Receiver<Live>>; // connects again by itself
  pub async fn tunnel(self:&Arc<Self>, to, job:&JobId, port:u16)->Result<Tunnel /*local_port; drop = closed*/>;
  pub fn connected(&self,to)->bool; pub fn link(&self,to)->Option<LinkView> /*direct or relay, delay*/; pub fn why_off(&self,to)->WhyOff; pub fn disconnect(&self,to); pub async fn set_relay(&self, Relay)->Result<()> /*cuts open streams*/; pub async fn close(&self);
  // pairing
  pub async fn invite(&self, what: InviteKind)->Result<InviteView>; pub fn cancel_invite(&self); pub async fn join(&self, code_or_link:&str)->Result<String /*pair id*/>; // wrong code = its Err
  pub fn pair_events(&self)->Receiver<PairEvent>; pub async fn answer(&self, pair:&str, reply: PairAnswer)->Result<()>; }
```

Known addresses are kept so PCs find each other again after both restart with new addresses (local discovery, or the last known address).

## Local API

`ps_core::api`: the requests and events between the window or `voy` and the service. The TypeScript types are made from it. After a change run `cargo test -p ps-core export_bindings`, which writes to `ui/src/api/gen`.
