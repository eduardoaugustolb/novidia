import type { Model } from "../models";
import { integer, readEnvironmentSetting, type SettingsReader } from "./config";
import { abortError, UpstreamError } from "./failures";
import type { GateLease } from "./gate";
import type { Completion } from "./protocol";
import type { Json, Step } from "./types";

type Run = (
  lease: GateLease, model: Model, payload: Json, signal: AbortSignal,
  sink: (event: Json) => boolean, reset: () => void, queueMs?: number,
) => Promise<Completion>;

export function createFlights(run: Run, settings: SettingsReader = readEnvironmentSetting) {
  /* ------------------------------------------------------------------ *
   * Single-flight
   *
   * Uma geração por `modelo + payload`. Quando o cliente estoura o timeout e
   * repete o mesmo pedido, a retentativa se pendura na geração que já está em
   * voo em vez de entrar de novo no fim da fila da NVIDIA. Se o cliente sai
   * sozinho, a geração sobrevive por `PLAYGROUND_FLIGHT_ABANDON` ms.
   * ------------------------------------------------------------------ */

  type Flight = {
    model: Model;
    log: Step[];
    bytes: number;
    truncated: boolean;
    waiters: Set<() => void>;
    readers: number;
    streaming: number;
    done: boolean;
    finishedAt: number;
    failure?: unknown;
    completion?: Completion;
    controller: AbortController;
    expiry?: ReturnType<typeof setTimeout>;
  };

  const flights = new Map<string, Flight>();
  // `0` desliga o reuso de gerações concluídas (o pedido idêntico volta a gerar).
  const reuseMs = () => {
    const value = Number(settings("PLAYGROUND_FLIGHT_REUSE") ?? 30_000);
    return Number.isFinite(value) && value >= 0 ? value : 30_000;
  };
  const logCap = 4 * 1024 * 1024;

  const flightKey = (model: Model, payload: Json, scope = "") => {
    const text = JSON.stringify(payload);
    return scope + ":" + model + ":" + text.length + ":" + Bun.hash(text).toString(36);
  };

  const notify = (flight: Flight) => {
    for (const wake of [...flight.waiters]) wake();
  };

  const forget = (flight: Flight, key: string) => {
    if (flights.get(key) === flight) flights.delete(key);
    if (flight.expiry) {
      clearTimeout(flight.expiry);
      flight.expiry = undefined;
    }
  };

  const arm = (flight: Flight, key: string, ms: number) => {
    if (!(ms > 0)) {
      forget(flight, key);
      return;
    }
    // Retenção limitada: sem isso muitos pedidos distintos guardariam logs grandes.
    if (flights.size > 64) {
      const oldest = [...flights].filter(([, done]) => done.done)
        .sort((a, b) => a[1].finishedAt - b[1].finishedAt)
        .slice(0, flights.size - 64);
      for (const [oldKey, old] of oldest) forget(old, oldKey);
    }
    if (flight.expiry) clearTimeout(flight.expiry);
    flight.expiry = setTimeout(() => {
      flight.expiry = undefined;
      forget(flight, key);
    }, ms);
    (flight.expiry as any).unref?.();
  };

  function createFlight(key: string, lease: GateLease, model: Model, payload: Json, queueMs?: number): Flight {
    const flight: Flight = {
      model, log: [], bytes: 0, truncated: false, waiters: new Set(),
      readers: 0, streaming: 0, done: false, finishedAt: 0,
      controller: new AbortController(),
    };
    flights.set(key, flight);
    void (async () => {
      try {
        flight.completion = await run(lease, model, payload, flight.controller.signal, event => {
          if (!flight.truncated) {
            flight.bytes += JSON.stringify(event).length;
            if (flight.bytes > logCap) {
              // Sem espaço para replicar: quem chegar depois abre a própria geração.
              flight.truncated = true;
              if (flights.get(key) === flight) flights.delete(key);
            }
          }
          // Quem já está lendo recebe pelo log; sem leitores, ele pode ser descartado.
          if (flight.readers === 0) flight.log = [];
          else flight.log.push({ kind: "event", event });
          notify(flight);
          // Sem ninguém consumindo em streaming a resposta ainda pode ser refeita.
          return flight.streaming > 0;
        }, () => {
          // Nova tentativa: descarta o que sobrou da anterior para quem chegar depois.
          flight.log = [];
          flight.bytes = 0;
          flight.truncated = false;
          notify(flight);
        }, queueMs);
      } catch (error) {
        flight.failure = error;
      } finally {
        flight.done = true;
        flight.finishedAt = Date.now();
        lease.release();
        notify(flight);
        if (flight.failure) forget(flight, key);
        else arm(flight, key, reuseMs());
      }
    })();
    return flight;
  }

  function attach(flight: Flight, streaming: boolean) {
    if (flight.readers === 0 && flight.expiry) {
      // Alguém voltou antes do abandono: a geração não é mais descartada.
      clearTimeout(flight.expiry);
      flight.expiry = undefined;
    }
    flight.readers++;
    if (streaming) flight.streaming++;
  }

  function detach(flight: Flight, key: string, streaming: boolean) {
    flight.readers = Math.max(0, flight.readers - 1);
    if (streaming) flight.streaming = Math.max(0, flight.streaming - 1);
    if (flight.readers > 0 || flight.done) return;
    // Cliente foi embora: mantém a geração viva pelo tempo da retentativa.
    if (flight.expiry) clearTimeout(flight.expiry);
    flight.expiry = setTimeout(() => {
      flight.expiry = undefined;
      flight.controller.abort();
    }, integer(settings("PLAYGROUND_FLIGHT_ABANDON"), 120_000));
    (flight.expiry as any).unref?.();
  }

  /** Replica o log da geração e acompanha os eventos novos. */
  async function* follow(flight: Flight, signal: AbortSignal): AsyncGenerator<Json, void, void> {
    let cursor = 0;
    for (;;) {
      while (cursor < flight.log.length) {
        const step = flight.log[cursor++];
        if (step.kind === "event") yield step.event;
      }
      if (flight.failure) throw flight.failure;
      if (flight.done) return;
      await new Promise<void>((resolve, reject) => {
        const onAbort = () => {
          flight.waiters.delete(wake);
          reject(abortError(signal));
        };
        const wake = () => {
          flight.waiters.delete(wake);
          signal.removeEventListener("abort", onAbort);
          resolve();
        };
        flight.waiters.add(wake);
        signal.addEventListener("abort", onAbort, { once: true });
        if (signal.aborted) onAbort();
      });
    }
  }

  /** Espera o fim de um voo sem streaming (resposta JSON). */
  function waitFlight(flight: Flight, signal: AbortSignal) {
    if (flight.done) return Promise.resolve();
    return new Promise<void>((resolve, reject) => {
      const onAbort = () => {
        flight.waiters.delete(wake);
        reject(new UpstreamError(499, "O cliente cancelou a requisição."));
      };
      const wake = () => {
        if (!flight.done) return;
        flight.waiters.delete(wake);
        signal.removeEventListener("abort", onAbort);
        resolve();
      };
      flight.waiters.add(wake);
      signal.addEventListener("abort", onAbort, { once: true });
      if (signal.aborted) onAbort();
    });
  }

  function find(key: string) {
    const flight = flights.get(key);
    if (flight?.done && Date.now() - flight.finishedAt >= reuseMs()) {
      forget(flight, key);
      return undefined;
    }
    return flight;
  }

  function close() {
    for (const flight of flights.values()) {
      if (flight.expiry) clearTimeout(flight.expiry);
      flight.controller.abort();
    }
    flights.clear();
  }

  return { key: flightKey, find, create: createFlight, attach, detach, follow, wait: waitFlight, close,
    get: (key: string) => flights.get(key),
    get size() { return flights.size; },
  };
}
