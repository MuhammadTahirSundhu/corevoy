import { PRODUCT } from '../config';

/** The sign of the app, with the line that everybody may read and change its code. */
export const MakerSign = () => <span className="sign" aria-hidden="true"><img src="icon.svg" alt="" width={72} height={72} /></span>;
export const MakerLine = () => <p className="maker"><MakerSign /><span>{PRODUCT} is open source</span></p>;
