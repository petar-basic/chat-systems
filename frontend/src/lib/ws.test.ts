import { describe, it, expect } from 'vitest';
import { isNewerStreamId } from './ws';

describe('isNewerStreamId', () => {
  it('compares both halves as numbers', () => {
    expect(isNewerStreamId('100-2', '100-1')).toBe(true);
    expect(isNewerStreamId('100-1', '100-2')).toBe(false);
    expect(isNewerStreamId('101-0', '100-9')).toBe(true);
  });

  it('does not compare ids as text', () => {
    // "9" sorts after "1" as a string, so a text comparison would call 9-0 newer.
    expect(isNewerStreamId('9-0', '100-0')).toBe(false);
    expect(isNewerStreamId('100-0', '9-0')).toBe(true);
  });

  it('treats the same position as not newer, so it cannot go backwards', () => {
    expect(isNewerStreamId('100-1', '100-1')).toBe(false);
  });

  it('accepts an unparseable id rather than getting stuck on it', () => {
    expect(isNewerStreamId('100-1', 'nonsense')).toBe(true);
  });
});
