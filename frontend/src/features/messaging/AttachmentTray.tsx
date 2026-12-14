import { AlertCircle, Mic, Play, RotateCw, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { formatBytes } from '@/lib/fileSize';
import type { PendingAttachment } from './useComposerAttachments';
import { fileKind, kindOf } from '@/lib/fileKinds';
import { clipClock } from '@/features/clips';

interface Props {
  items: PendingAttachment[];
  onRemove: (localId: string) => void;
  onRetry: (localId: string) => void;
}

export function AttachmentTray({ items, onRemove, onRetry }: Props) {
  const { t } = useTranslation('messages');
  if (items.length === 0) return null;
  const failed = items.find((item) => item.status === 'failed');
  return (
    <div className="px-3 pt-3">
      <div className="flex gap-2 overflow-x-auto" data-qa="attachment-tray">
        {items.map((item) => (
          <TrayItem
            key={item.localId}
            item={item}
            onRemove={() => onRemove(item.localId)}
            onRetry={() => onRetry(item.localId)}
          />
        ))}
      </div>
      {failed && (
        <p className="mt-1.5 text-xs text-danger" role="alert" data-qa="attachment-tray-error">
          {failed.error
            ? t('tray.notUploaded', { name: failed.name, reason: failed.error })
            : t('tray.notUploadedNoReason', { name: failed.name })}
        </p>
      )}
    </div>
  );
}

function TrayItem({
  item,
  onRemove,
  onRetry,
}: {
  item: PendingAttachment;
  onRemove: () => void;
  onRetry: () => void;
}) {
  const { t } = useTranslation(['messages', 'common']);
  const kind = fileKind(item.mimeType, item.name);
  const kindName = kindOf(item.mimeType, item.name);
  const Icon = kind.icon;
  return (
    <div
      data-qa="attachment-tray-item"
      data-status={item.status}
      className="group/tray relative flex h-16 shrink-0 items-center gap-2 overflow-hidden rounded-lg border border-line bg-raised/40"
      data-tooltip={item.name}
    >
      {item.clip ? (
        <div
          className="relative flex h-16 w-24 items-center justify-center bg-black/60 text-white"
          data-qa="attachment-tray-clip"
        >
          {item.posterUrl && (
            <img src={item.posterUrl} alt="" className="absolute inset-0 h-full w-full object-cover" />
          )}
          {item.clip.kind === 'audio' ? (
            <Mic className="relative h-5 w-5" />
          ) : (
            <Play className="relative h-5 w-5" />
          )}
          <span className="absolute bottom-1 left-1 rounded bg-black/70 px-1 text-3xs tabular-nums">
            {clipClock(item.clip.duration_ms)}
          </span>
        </div>
      ) : item.previewUrl ? (
        <img src={item.previewUrl} alt="" className="h-16 w-16 object-cover" />
      ) : (
        <div className="flex w-52 items-center gap-2 px-2">
          <span className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-md ${kind.tone}`}>
            <Icon className="h-4 w-4" />
          </span>
          <span className="min-w-0">
            <span className="block truncate text-sm text-fg-soft">{item.name}</span>
            <span className="block text-xs text-muted">
              {t(`fileKinds.${kindName}`, { ns: 'common' })} · {formatBytes(item.size)}
            </span>
          </span>
        </div>
      )}
      {item.status === 'uploading' && (
        <div className="absolute inset-x-0 bottom-0 h-1 bg-black/30">
          <div
            role="progressbar"
            aria-label={t('tray.uploading', { name: item.name })}
            aria-valuenow={Math.round(item.progress * 100)}
            aria-valuemin={0}
            aria-valuemax={100}
            className="h-full bg-purple-500 transition-[width]"
            style={{ width: `${Math.round(item.progress * 100)}%` }}
          />
        </div>
      )}
      {item.status === 'failed' && (
        <button
          type="button"
          onClick={onRetry}
          aria-label={t('tray.retry', { name: item.name })}
          data-tooltip={item.error ?? t('tray.failed')}
          data-qa="attachment-tray-retry"
          className="group/retry absolute inset-0 flex items-center justify-center bg-black/60 text-danger hover:text-white"
        >
          <AlertCircle className="h-5 w-5 group-hover/retry:hidden" />
          <RotateCw className="hidden h-5 w-5 group-hover/retry:block" />
        </button>
      )}
      <button
        type="button"
        onClick={onRemove}
        aria-label={t('attachments.remove', { name: item.name })}
        data-tooltip={t('attachments.remove', { name: item.name })}
        data-qa="attachment-tray-remove"
        className="absolute right-1 top-1 rounded-full bg-black/70 p-0.5 text-white opacity-80 transition hover:opacity-100"
      >
        <X className="h-3 w-3" />
      </button>
    </div>
  );
}
