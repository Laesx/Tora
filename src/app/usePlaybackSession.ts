import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { DetectedMediaSession } from "@/lib/types";
import { toraApi } from "@/lib/api";
import { log } from "@/lib/log";

const sameFile = (a: DetectedMediaSession, b: DetectedMediaSession) =>
  a.cleaned_media_title === b.cleaned_media_title && a.player_name === b.player_name;

/**
 * What is playing, as the engine reports it (`playback-changed`: only when something visible changed;
 * changes made through a command come back from that command instead, for `setSession`). `onNewSession`
 * runs when a different file starts playing, `onScrobbled` when the engine updated the episode.
 * Starts once `ready`, so the handlers can rely on what loads first.
 */
export function usePlaybackSession(
  ready: boolean,
  handlers: {
    onNewSession: (session: DetectedMediaSession) => void;
    onScrobbled: (session: DetectedMediaSession) => void;
  }
) {
  const [activeSession, setActiveSession] = useState<DetectedMediaSession | null>(null);
  const sessionRef = useRef<DetectedMediaSession | null>(null);
  const handlersRef = useRef(handlers);
  handlersRef.current = handlers;

  const setSession = useCallback((session: DetectedMediaSession | null) => {
    sessionRef.current = session;
    setActiveSession(session);
  }, []);

  useEffect(() => {
    if (!ready) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    // An event that arrives while the first session is being asked for is the newer one
    let heard = false;

    const receive = (session: DetectedMediaSession | null) => {
      const prev = sessionRef.current;
      if (session && (!prev || !sameFile(prev, session))) handlersRef.current.onNewSession(session);
      if (session?.matched_anime_id && session.auto_synced && !prev?.auto_synced) {
        handlersRef.current.onScrobbled(session);
      }
      setSession(session);
    };

    void (async () => {
      try {
        const stop = await listen<DetectedMediaSession | null>("playback-changed", (e) => {
          heard = true;
          receive(e.payload);
        });
        if (disposed) return stop();
        unlisten = stop;
        // Something may already have been playing before this page was there to hear it
        const current = await toraApi.getPlaybackSession();
        if (current && !disposed && !heard) receive(current);
      } catch (e) {
        log.error("playback", "Failed to follow the playback session", e);
      }
    })();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [ready, setSession]);

  return [activeSession, setSession] as const;
}
