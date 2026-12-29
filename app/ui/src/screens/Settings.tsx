import { Fragment } from 'react';
import { SYSTEM } from '../lib/system';
import { call } from '../api/api';
import type { StateView } from '../api/gen/StateView';
import { TIPS } from '../lib/tips';
import { Button, copyText, Row, Seg, Switch } from '../parts/controls';
import { giving } from '../lib/model';
import { open, say, setBorrow, setLend, setSettings, useApp } from '../state/app';
import { copyReport } from './History';
import { groupOf } from './People';
import { MAKER } from '../config';
import { MakerSign } from '../parts/Maker';

/** In a few words: which agents of this PC find Corevoy. */
function found(v: StateView) {
  const names = v.agents.filter((a) => a.added).map((a) => a.name);
  if (!v.settings.agents) return 'They cannot find Corevoy';
  if (!names.length) return 'None found on this PC yet';
  return names.length > 2 ? `${names[0]}, ${names[1]} and ${names.length - 2} more` : names.join(' and ');
}

export function Settings() {
  const v = useApp((s) => s), s = v.settings;
  const relay = { off: 'Only the same network or a VPN', public: 'Uses public relays when needed', custom: 'Uses your own relay' }[s.relay.kind], team = groupOf(v, null);
  return (
    <div className="body setg">
      <section className="card">
        <h2>This PC</h2>
        <div className="rows">
          <Switch icon="run" title="Get power" sub="Run jobs on other PCs" on={v.borrow} run={() => setBorrow(!v.borrow)} tip={TIPS.borrow} />
          <Switch icon="share" className="ld" title="Give power" sub="Others run jobs here" on={giving(v)} run={() => setLend(!giving(v))} tip={TIPS.lend} />
          <Switch icon="pc" title={`Start with ${SYSTEM}`} sub="Ready after you sign in" on={s.start_with_windows} run={() => setSettings({ start_with_windows: !s.start_with_windows })} tip={TIPS.boot} />
          <Switch icon="bell" title="Notices" sub="When a job ends or asks" on={s.notices} run={() => setSettings({ notices: !s.notices })} tip={TIPS.notices} />
          <Row icon="person" title={v.person || 'Your name'} sub={v.pc_name}><Button run={() => open({ d: 'profile' })} tip={TIPS.profile}>Change</Button></Row>
          <Row icon="gear" title="Set up again" sub="Role, limit and group"><Button run={() => open({ d: 'setup' })} tip={TIPS.setup}>Open</Button></Row>
        </div>
        <h2>Colours</h2>
        <Seg label="Colours" value={s.theme} run={(theme) => setSettings({ theme })} list={[{ value: 'system', label: `Like ${SYSTEM}`, tip: TIPS.theme }, { value: 'light', label: 'Light', tip: TIPS.theme }, { value: 'dark', label: 'Dark', tip: TIPS.theme }]} />
      </section>
      <section className="card">
        <h2>AI tools</h2>
        <div className="rows">
          <Switch icon="agent" title="Coding agents" sub={found(v)} on={s.agents} run={() => setSettings({ agents: !s.agents })} tip={`${TIPS.agents}${v.agents.length ? ` Found here: ${v.agents.map((a) => a.problem ? `${a.name} (not added: ${a.problem})` : a.name).join(', ')}.` : ''}`} />
          <Switch icon="run" title="Open Claude chats" sub={!v.claude.installed ? 'Claude Code is not on this PC' : v.claude.hook_on ? 'Heavy commands run elsewhere' : 'Everything runs on this PC'} on={v.claude.hook_on}
            run={async () => { if (!v.claude.installed) return say('Claude Code was not found on this PC'); await call('claude_hook', { enable: !v.claude.hook_on, project: null }); }} tip={TIPS.claude} />
          <Row icon="lock" title="AI sign-ins" sub="Stay in your private space"><Button run={() => open({ d: 'privacy' })} tip="Where your AI sign-in is, and how to wipe it.">Details</Button></Row>
        </div>
        <h2>Safety</h2>
        <div className="rows">
          <Row icon="net" title="Over the internet" sub={relay}><Button run={() => open({ d: 'relay' })} tip={TIPS.relay}>Change</Button></Row>
          <Row icon="team" title="Recovery code" sub="If the owner’s PC breaks"><Button disabled={!team} run={() => open({ d: 'recovery' })} tip={TIPS.recovery}>Open</Button></Row>
          <Row icon="history" title="Log and privacy" sub={`Kept ${s.audit_days} days`}><Button run={() => open({ d: 'privacy' })} tip={TIPS.privacy}>Change</Button></Row>
          <Row icon="shield" title="Updates" sub={`Version ${v.version}`}><Button run={() => open({ d: 'updates' })} tip={TIPS.updates}>Details</Button></Row>
        </div>
      </section>
      <section className="card">
        <h2>Plan</h2>
        <div className="rows"><Row icon="plan" title="Free and open source" sub="No account, no card"><Button run={() => open({ d: 'plan' })} tip={TIPS.plan}>Details</Button></Row></div>
        <h2>Help</h2>
        <div className="rows">
          <Row icon="live" title="How it works" sub="Short pictures"><Button run={() => open({ d: 'how' })} tip={TIPS.how}>Play</Button></Row>
          <Row icon="file" title="Report a problem" sub="Without code or passwords"><Button run={copyReport} tip={TIPS.report}>Copy</Button></Row>
          <Row icon="file" title="Terms and privacy" sub="A short draft"><Button run={() => open({ d: 'terms' })} tip="The rules for using the app.">Read</Button></Row>
        </div>
        <h2>Open source</h2>
        <div className="rows"><div className="made"><MakerSign /><span><b>{MAKER.name}</b><small>{MAKER.repo.split('/').map((t, i) => <Fragment key={t}>{i > 0 && <>/<wbr /></>}{t}</Fragment>)}</small></span><Button run={() => copyText(`https://${MAKER.repo}`).then(() => say('Address copied'))} tip="Copies the address of the project, for the code, questions and help.">Copy</Button></div></div>
        <h2>Remove</h2>
        <div className="rows"><Row icon="plug" title="Remove the app" sub="Your own files stay"><Button className="no" run={() => open({ d: 'remove' })} tip={TIPS.remove}>Remove</Button></Row></div>
      </section>
    </div>
  );
}
