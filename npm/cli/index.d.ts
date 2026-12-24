/**
 * Returns the absolute path of the native `grimoire_css` binary for this platform.
 * Throws an error that names the platform and the ways out when npm did not install it.
 */
export function binaryPath(): string;
