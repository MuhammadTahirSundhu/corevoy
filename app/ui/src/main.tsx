import '@fontsource-variable/geist/wght.css';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import { Guard } from './parts/Guard';
import { noteFault } from './lib/crash';
import { start } from './state/app';
import './styles.css';

const root = document.getElementById('root');
if (root) createRoot(root, { onUncaughtError: (e) => { noteFault('window', e); }, onCaughtError: () => undefined }).render(<StrictMode><Guard name="window" as="page"><App /></Guard></StrictMode>);
void start();
