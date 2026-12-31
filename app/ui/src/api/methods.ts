import type {
  AuditCheck, Conflict, DirectFolder, DirectHello, DiskView, Entry, FileChange, FileVersion, GroupCreated, InviteView, JobId, PairView, Request, ReviewDone, SetupCheck, StateView,
} from './types';

export type Method = Request['method'];
export type Params<M extends Method> = Extract<Request, { method: M }> extends { params: infer P } ? P : undefined;

/** What each method answers with. Methods that are not in here answer with nothing. */
type Answers = {
  subscribe: StateView; get_state: StateView; check_pc: SetupCheck; create_group: GroupCreated; invite: InviteView; join: PairView;
  create_pass: InviteView; list_changes: FileChange[]; list_conflicts: Conflict[]; list_versions: FileVersion[]; start_job: JobId; continue_job: JobId;
  job_output: string; list_audit: Entry[]; check_audit: AuditCheck; make_report: string; disk_use: DiskView; clean_disk: DiskView; review_files: ReviewDone; agents_on: boolean;
  direct_hello: DirectHello; direct_run: JobId; direct_list: DirectFolder; direct_get: string; direct_put: boolean;
};
export type Answer<M extends Method> = M extends keyof Answers ? Answers[M] : null;

/** Every method of the background program. The compiler refuses this list when one is missing. */
const ALL: Record<Method, true> = {
  subscribe: true, get_state: true, set_profile: true, set_roles: true, set_policy: true, pause: true, resume: true, set_settings: true,
  check_pc: true, install_space: true, install_space_on: true, remove_space: true, create_group: true, invite: true, cancel_invite: true, join: true,
  approve_pair: true, remove_member: true, restore_member: true, set_owner: true, leave_group: true, use_recovery: true, create_pass: true,
  cancel_pass: true, add_project: true, remove_project: true, set_project: true, delete_copy: true, list_changes: true, list_conflicts: true,
  resolve_conflict: true, list_versions: true, restore_version: true, review_file: true, review_files: true, start_job: true, stop_job: true, rerun_job: true, continue_job: true,
  job_output: true, job_input: true, resize_job: true, list_audit: true, check_audit: true, make_report: true, disk_use: true,
  clean_disk: true, claude_hook: true, agents_on: true, agree_pc: true,
  direct_on: true, direct_off: true, direct_hello: true, direct_run: true, direct_list: true, direct_get: true, direct_put: true, direct_stop: true,
};
export const METHODS = Object.keys(ALL) as Method[];
