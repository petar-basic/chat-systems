import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { AttachmentTray } from './AttachmentTray';
import type { PendingAttachment } from './useComposerAttachments';

const hostile = '<img src=x onerror="alert(1)"> {{name}}';

const item = (localId: string, status: PendingAttachment['status']): PendingAttachment => ({
  localId,
  name: `${hostile}.docx`,
  size: 1536 * 1024,
  mimeType: 'application/octet-stream',
  previewUrl: null,
  progress: 0.5,
  status,
  error: null,
  fileId: null,
  url: null,
  width: null,
  height: null,
});

describe('AttachmentTray in Japanese', () => {
  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('names the kind and each control after the file, as text', async () => {
    await i18n.changeLanguage('ja');
    render(
      <AttachmentTray
        items={[item('a', 'uploading'), item('b', 'failed')]}
        onRemove={vi.fn()}
        onRetry={vi.fn()}
      />,
    );
    const name = `${hostile}.docx`;
    expect(screen.getAllByText('文書 · 1.5 MB')).toHaveLength(2);
    expect(screen.getByLabelText(`${name} をアップロード中`)).toBeInTheDocument();
    const retry = screen.getByRole('button', { name: `${name} のアップロードを再試行` });
    expect(retry).toHaveAttribute('data-tooltip', 'アップロードに失敗しました');
    expect(screen.getAllByRole('button', { name: `${name} を外す` })).toHaveLength(2);
    expect(document.querySelector('[onerror]')).toBeNull();
  });
});

describe.each([
  [
    'en',
    (name: string, reason: string) => `${name} did not upload: ${reason}. Retry it or remove it to send.`,
    (name: string) => `${name} did not upload: the upload failed. Retry it or remove it to send.`,
  ],
  [
    'ja',
    (name: string, reason: string) =>
      `${name} をアップロードできませんでした（${reason}）。もう一度試すか、外してから送信してください。`,
    (name: string) => `${name} をアップロードできませんでした。もう一度試すか、外してから送信してください。`,
  ],
])('a file that did not upload (%s)', (language, withReason, withoutReason) => {
  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('says so with the reason, as text', async () => {
    await i18n.changeLanguage(language);
    const failed = { ...item('b', 'failed'), error: hostile };
    render(<AttachmentTray items={[failed]} onRemove={vi.fn()} onRetry={vi.fn()} />);

    expect(screen.getByTestId('attachment-tray-error').textContent).toBe(
      withReason(`${hostile}.docx`, hostile),
    );
    expect(document.querySelector('[onerror]')).toBeNull();
  });

  it('says so without a reason', async () => {
    await i18n.changeLanguage(language);
    render(<AttachmentTray items={[item('b', 'failed')]} onRemove={vi.fn()} onRetry={vi.fn()} />);

    expect(screen.getByTestId('attachment-tray-error').textContent).toBe(withoutReason(`${hostile}.docx`));
  });
});
