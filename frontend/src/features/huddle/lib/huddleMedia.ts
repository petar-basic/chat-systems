export type TrackKind = 'audio' | 'camera' | 'screen';

export type LocalMedia = Record<TrackKind, MediaStreamTrack | null>;

export interface MediaHandlers {
  onTrack: (peerId: string, stream: MediaStream | null, kind: TrackKind) => void;
  onSpeakers: (userIds: string[]) => void;
  onDisconnected: (why: 'elsewhere' | 'lost') => void;
}
