import { Component, type ReactNode } from 'react';
import { PRODUCT } from '../config';
import { faultReport, noteFault } from '../lib/crash';
import { app, say, shut } from '../state/app';
import { copyText } from './controls';

interface Props {
  /** Where it is, for the report. */
  name: string;
  /** page: around the whole window. part: a screen or a dialog. quiet: a small part that may be missing. */
  as: 'page' | 'part' | 'quiet';
  children: ReactNode;
}
/** A fault in one part never empties the window. The buttons are plain, so that they work when everything else does not. */
export class Guard extends Component<Props, { bad: boolean }> {
  state = { bad: false };
  static getDerivedStateFromError() { return { bad: true }; }
  componentDidCatch(e: unknown) {
    noteFault(this.props.name, e);
    // The next news from the background program often repairs a small part by itself.
    if (this.props.as === 'quiet') this.timer = window.setTimeout(this.again, 3000);
  }
  componentWillUnmount() { clearTimeout(this.timer); }
  timer = 0;
  again = () => this.setState({ bad: false });
  render() {
    const { as, name, children } = this.props;
    if (!this.state.bad) return children;
    if (as === 'quiet') return null;
    const Head = as === 'page' ? 'h1' : 'h2', dialog = name.startsWith('dialog');
    return (
      <div className={`fault ${as === 'page' ? 'opening' : dialog ? 'stack' : 'card'}`} role="alert">
        <Head id={dialog ? 'dh' : undefined} tabIndex={-1}>This part has a problem</Head>
        <p className="soft">{as === 'page' ? `${PRODUCT} goes on in the background. Running jobs are safe.` : 'Everything else goes on. Running jobs are safe.'}</p>
        <div className="row">
          <button type="button" className="go" data-tip="Draws this part again." onClick={() => { if (as === 'page') shut(); this.again(); }}>Try again</button>
          <button type="button" data-tip="Copies what went wrong. It holds no files and no passwords." onClick={() => { copyText(faultReport(app.get().state?.version ?? '')).then(() => say('Report copied'), () => say('Copying did not work', { bad: true })); }}>Copy report</button>
          {dialog && <button type="button" data-tip="Closes this window." onClick={shut}>Close</button>}
        </div>
      </div>
    );
  }
}
