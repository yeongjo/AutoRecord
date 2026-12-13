import { invoke } from '@tauri-apps/api/core';

export const request = <T,>(route: string, data: object = {}) => invoke<T>('backend_request', { route, data });
export type Clip = { start: number; end: number; selected: boolean; suitability_score?: number | null; bookmarks?: { seconds: number; source: string; laughter_score?: number | null }[] };
export type WaveformData = { duration: number; step: number; peaks: number[] };
export const requestWaveform = async (id: string, active: () => boolean): Promise<WaveformData | null> => {
  while (active()) {
    const result = await request<WaveformData & { busy?: boolean; error?: string }>('project_waveform', { id });
    if (result.error) throw new Error(result.error);
    if (!result.busy) return result;
    await new Promise(resolve => setTimeout(resolve, 500));
  }
  return null;
};
export type Item = { id: string; name: string; pending?: boolean; failed?: boolean; progress?: number; message?: string };
export type AudioTrack = { index: number; name: string; enabled: boolean };
export type AudioPreview = { index: number; name: string; url: string; waveform: WaveformData };
export type Project = { audio_tracks?: AudioTrack[]; audio_only?: boolean; video: string; duration: number; clips: Clip[]; padding?: { before: number; after: number }; detection?: { threshold: number; hits: number; cooldown: number }; sample_count?: number; max_laughter_score?: number; review_regions?: { start: number; end: number; label: string; score: number }[] };
export type ShareConfig = {
  discord: { configured: boolean; alias: string; max_mb: 10 | 25 | 50; webhook_preview: string };
  youtube: { has_client: boolean; client_id_preview: string; connected: boolean };
};
export type ShareResult = { target: 'discord' | 'youtube'; done?: boolean; url?: string; message?: string };
export type ProjectState = { parts?: import('./player').Part[]; id: string; project: Project; video_url: string; thumbnail_url?: string; busy: boolean; progress?: number | null; message: string; preview_ready: boolean; output?: string | null; can_undo?: boolean; can_redo?: boolean; share?: ShareResult | null };
export type LiveSample = { seconds: number; source: string; laughter_score: number; rms_dbfs: number };
export type Recording = { bookmark_hotkey?: string; keyword_status?: string; audio_only?: boolean; recording: boolean; busy: boolean; seconds: number; bookmarks: number; message: string; video: string | null; preview?: string; preview_seconds?: number; interrupted?: boolean; replay?: boolean; replay_seconds?: number; saving?: boolean; auto_laughter?: boolean; checks_per_second?: number; threshold?: number; hits?: number; live_samples?: LiveSample[]; live_error?: string | null };
export type Analysis = { busy: boolean; progress: number; message: string; id: string | null };
export type Scores = { available: boolean; step: number; series: { source: string; points: [number, number][] }[] };

export const timecode = (seconds: number) => {
  const ms = Math.max(0, Math.round(seconds * 1000));
  return [Math.floor(ms / 3600000), Math.floor(ms / 60000) % 60, Math.floor(ms / 1000) % 60].map(value => String(value).padStart(2, '0')).join(':') + '.' + String(ms % 1000).padStart(3, '0');
};
