import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, waitFor } from '@testing-library/react';
import { onBackButtonPress } from '@tauri-apps/api/app';
import { useEscapeToClose } from './useEscapeToClose';

const unregister = vi.fn(async () => undefined);

vi.mock('@/lib/phoneApp', () => ({ inPhoneApp: true, inAndroidApp: true }));
vi.mock('@tauri-apps/api/app', () => ({ onBackButtonPress: vi.fn() }));

function Closer({ onClose }: { onClose: () => void }) {
  useEscapeToClose(onClose);
  return null;
}

describe('the Back button in the Android app', () => {
  beforeEach(() => {
    unregister.mockClear();
    vi.mocked(onBackButtonPress)
      .mockReset()
      .mockResolvedValue({ unregister } as never);
  });

  it('closes what was opened last', () => {
    const outer = vi.fn();
    const inner = vi.fn();
    render(
      <>
        <Closer onClose={outer} />
        <Closer onClose={inner} />
      </>,
    );
    expect(onBackButtonPress).toHaveBeenCalledOnce();
    vi.mocked(onBackButtonPress).mock.calls[0][0]({ canGoBack: false });
    expect(inner).toHaveBeenCalledOnce();
    expect(outer).not.toHaveBeenCalled();
  });

  it('goes back to the system once nothing is open', async () => {
    const { unmount } = render(<Closer onClose={vi.fn()} />);
    expect(unregister).not.toHaveBeenCalled();
    unmount();
    await waitFor(() => expect(unregister).toHaveBeenCalledOnce());
  });
});
