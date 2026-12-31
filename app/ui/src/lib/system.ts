/** The system this window runs on, for the words on the screen. */
export const LINUX = /Linux/.test(navigator.userAgent);
export const SYSTEM = LINUX ? 'Linux' : 'Windows';
/** Jobs of others run here: in Windows an own Ubuntu, on Linux closed spaces directly in the system. */
export const SPACE = LINUX ? 'closed space' : 'private Ubuntu';
export const SPACE_NAME = LINUX ? 'Closed space' : 'Private Ubuntu';
/** The disk with the closed place is not connected, or locked. */
export const diskAway = (disk: string) => `Disk ${disk} with the ${SPACE} is not here. Connect or unlock it. Nothing is deleted.`;
export const APPROVE = LINUX ? 'Linux asks for your administrator password once.' : 'Windows may ask for your approval once.';
