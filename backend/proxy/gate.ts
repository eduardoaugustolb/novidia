import { adapters, type AnyModel, type Model } from "../models";
import { abortError, BusyError, ModelCircuitError, UpstreamError, sleep, type Failure } from "./failures";
import { defaultTransportOrder, type TransportMode, type TransportOrder } from "./config";

type Waiter = { wake: () => void };
type Rating = { success: number; latency?: number; msPerToken?: number; lastPicked?: number };

const modelCooldownMs = 15_000;

export type GateLease = {
  readonly recoveryProbe?: boolean;
  readonly index: number;
  switchAccount: (exclude: ReadonlySet<number>, preferTier?: number, onlyTier?: boolean) => number | null;
  release: () => void;
};

/**
 * Semáforo com fila, cooldown por conta e troca automática em falhas.
 *
 * Não há intervalo mínimo entre requisições: em uso normal `enter` resolve sem
 * esperar. Um 429/529 coloca apenas a conexão atingida em cooldown, e falhas de
 * navegador/timeout degradam suavemente o perfil sem travar os demais.
 */
export class Gate {
  private active = 0;
  private accounts: {
    active: number;
    perModel: Map<AnyModel, number>;
    paused?: boolean;
    exclusive?: boolean;
    tier: number;
    latency?: number;
    ratings: Map<AnyModel, Rating>;
    revision: number;
    until: number;
    degradedUntil: number;
    failures: number;
  }[];
  private circuits = new Map<AnyModel, { failedAt: number; until: number; probing: boolean }>();
  private next = 0;
  private picks = new Map<AnyModel, number>();
  private queue = new Set<Waiter>();
  /** Contas retiradas que ainda têm geração em andamento. */
  private retiring = new Set<number>();
  private cooldownTimer: ReturnType<typeof setTimeout> | undefined;
  private order: TransportOrder = defaultTransportOrder;
  private mode: TransportMode = "both";

  constructor(
    private total: number | undefined,
    private perModelLimit: number,
    private capacity: number,
    private maxWait: number,
    exclusive: boolean[],
    private supports: (index: number, model: AnyModel) => boolean,
    private accountConcurrency?: number,
    private retired?: (index: number) => void,
  ) {
    this.accounts = exclusive.map(exclusive => ({
      active: 0,
      perModel: new Map(),
      ratings: new Map(),
      revision: 0,
      exclusive,
      tier: exclusive ? 1 : 0,
      until: 0,
      degradedUntil: 0,
      failures: 0,
    }));
  }

  add(tier = 0) {
    this.accounts.push({
      active: 0,
      perModel: new Map(),
      ratings: new Map(),
      revision: 0,
      tier,
      until: 0,
      degradedUntil: 0,
      failures: 0,
    });
    this.wake();
  }

  pause(index: number, paused: boolean) {
    const account = this.accounts[index];
    if (paused && account.active) return false;
    account.paused = paused;
    this.wake();
    return true;
  }

  /**
   * Tira a conta do rodízio sem interromper nada. Devolve `true` quando ela já
   * está livre; com geração em andamento, avisa no `release` correspondente.
   */
  retire(index: number) {
    const account = this.accounts[index];
    if (!account) return true;
    account.paused = true;
    this.wake();
    if (!account.active) return true;
    this.retiring.add(index);
    return false;
  }

  get capacityLimit() {
    return this.total ?? Math.max(2, this.accounts.length * (this.accountConcurrency ?? 1));
  }

  limits() {
    return {
      total: this.capacityLimit,
      concurrency: this.total,
      perModel: this.perModelLimit,
      perAccount: this.accountConcurrency,
      queue: this.capacity,
      queueTimeout: this.maxWait,
    };
  }

  configure(limits: { concurrency?: number; perModel: number; perAccount?: number; queue: number; queueTimeout: number },
    order: TransportOrder, mode: TransportMode) {
    this.total = limits.concurrency;
    this.perModelLimit = limits.perModel;
    this.accountConcurrency = limits.perAccount;
    this.capacity = limits.queue;
    this.maxWait = limits.queueTimeout;
    this.order = order;
    this.mode = mode;
    this.wake();
  }

  transportEnabled(api: boolean) {
    return this.mode === "both" || this.mode === (api ? "api" : "playground");
  }

  private findAvailableAccount(
    model: AnyModel,
    exclude?: ReadonlySet<number>,
    preferredTiers?: readonly (number | null)[],
    ignoreGlobalLimit = false,
  ) {
    if (!ignoreGlobalLimit && this.active >= this.capacityLimit) return -1;
    const now = Date.now();
    const tiers = preferredTiers ?? (this.order === "balanced" ? [null] : this.order === "api" ? [1, 0] : [0, 1]);
    for (const healthyOnly of [true, false]) {
      for (const tier of tiers) {
        const candidates: number[] = [];
        for (let offset = 0; offset < this.accounts.length; offset++) {
          const index = (this.next + offset) % this.accounts.length;
          if (exclude?.has(index)) continue;
          const account = this.accounts[index];
          if (healthyOnly && now < account.degradedUntil) continue;
          if ((tier === null || account.tier === tier) && this.hasSlot(index, model)) candidates.push(index);
        }
        if (candidates.length) return this.pick(candidates, model);
      }
    }
    return -1;
  }

  revision(index: number) {
    return this.accounts[index].revision;
  }

  resetAccount(index: number) {
    const account = this.accounts[index];
    account.revision++;
    account.ratings.clear();
    account.latency = undefined;
    account.failures = account.until = account.degradedUntil = 0;
    this.wake();
  }

  record(index: number, model: AnyModel, ms?: number, msPerToken?: number) {
    const account = this.accounts[index];
    const rating: Rating = account.ratings.get(model) ?? { success: 1 };
    rating.success = rating.success * 0.8 + (ms === undefined ? 0 : 0.2);
    if (ms !== undefined) {
      rating.latency = rating.latency === undefined ? ms : rating.latency * 0.7 + ms * 0.3;
      account.latency = account.latency === undefined ? ms : account.latency * 0.7 + ms * 0.3;
      account.failures = 0;
      account.degradedUntil = 0;
    }
    if (msPerToken !== undefined) {
      rating.msPerToken = rating.msPerToken === undefined ? msPerToken : rating.msPerToken * 0.7 + msPerToken * 0.3;
    }
    account.ratings.set(model, rating);
  }

  /** Degrada suavemente uma conta após falha não-rate-limit para priorizar contas saudáveis. */
  penalize(index: number, failure: Failure) {
    const account = this.accounts[index];
    if (!account) return;
    account.failures++;
    const penalty = failure === "auth" || failure === "consent"
      ? Math.min(60_000, 15_000 * account.failures)
      : Math.min(30_000, 5_000 * account.failures);
    account.degradedUntil = Math.max(account.degradedUntil, Date.now() + penalty);
  }

  private pick(candidates: number[], model: AnyModel) {
    if (candidates.length === 1) return candidates[0];
    const untried = candidates.find(index => !this.accounts[index].ratings.has(model));
    if (untried !== undefined) return untried;
    let best = candidates[0];
    let bestScore = -1;
    let oldest = best;
    let oldestPick = Infinity;
    let totalMsPerToken = 0;
    let throughputSamples = 0;
    for (const index of candidates) {
      const msPerToken = this.accounts[index].ratings.get(model)?.msPerToken;
      if (msPerToken === undefined) continue;
      totalMsPerToken += msPerToken;
      throughputSamples++;
    }
    const fallbackMsPerToken = throughputSamples ? totalMsPerToken / throughputSamples : 0;
    for (const index of candidates) {
      const account = this.accounts[index];
      const rating = account.ratings.get(model);
      const lastPicked = rating?.lastPicked ?? 0;
      if (lastPicked < oldestPick) {
        oldest = index;
        oldestPick = lastPicked;
      }
      if (!rating) continue;
      // Estima o tempo de uma resposta de referência de 128 tokens.
      const score = rating.latency === undefined ? 0 : rating.success /
        (Math.max(1, rating.latency) + 128 * (rating.msPerToken ?? fallbackMsPerToken)) / (1 + account.active);
      if (score > bestScore) {
        bestScore = score;
        best = index;
      }
    }
    const picks = this.picks.get(model) ?? 0;
    // Volta a medir origens pouco usadas quando há vagas para escolher.
    if (picks - oldestPick >= 8 * candidates.length) return oldest;
    return best;
  }

  private markPicked(index: number, model: AnyModel) {
    const picks = (this.picks.get(model) ?? 0) + 1;
    this.picks.set(model, picks);
    const ratings = this.accounts[index].ratings;
    const rating: Rating = ratings.get(model) ?? { success: 1 };
    rating.lastPicked = picks;
    ratings.set(model, rating);
  }

  circuitError(model: AnyModel, phase: "dispatch" | "active" | "probe" = "dispatch") {
    const circuit = this.circuits.get(model);
    if (!circuit?.until || phase === "probe") return;
    const remaining = circuit.until - Date.now();
    if (remaining > 0 || circuit.probing || phase === "active") {
      return new ModelCircuitError(Math.max(1, Math.ceil(remaining / 1_000)));
    }
  }

  recordModelOutcome(model: AnyModel, ok: boolean, recoveryProbe: boolean) {
    const circuit = this.circuits.get(model);
    if (ok) {
      if (recoveryProbe || !circuit?.until) this.circuits.delete(model);
      return;
    }
    const now = Date.now();
    if (circuit && (recoveryProbe || (!circuit.until && now - circuit.failedAt <= modelCooldownMs))) {
      circuit.until = now + modelCooldownMs;
      this.wake();
    } else if (!circuit?.until) {
      this.circuits.set(model, { failedAt: now, until: 0, probing: false });
    }
  }

  /**
   * Vagas simultâneas por conexão. Sem `PLAYGROUND_ACCOUNT_CONCURRENCY`, uma
   * conta só (perfil do Playground) segue o limite por modelo, e com várias
   * conexões cada uma roda uma geração por vez.
   */
  private accountLimit(index: number) {
    if (this.accountConcurrency !== undefined) return this.accountConcurrency;
    return this.accounts.length === 1 && !this.accounts[index].exclusive ? Infinity : 1;
  }

  private hasSlot(index: number, model: AnyModel) {
    const account = this.accounts[index];
    return !account.paused && Date.now() >= account.until
      && this.transportEnabled(account.tier === 1)
      && this.supports(index, model)
      && account.active < this.accountLimit(index)
      && (account.perModel.get(model) ?? 0) < this.perModelLimit;
  }

  /** Consulta somente-leitura usada pelo orquestrador para checar vaga imediata sem alterar o ponteiro. */
  hasAvailableSlot(model: AnyModel) {
    if (this.active >= this.capacityLimit || this.circuitError(model)) return false;
    for (let index = 0; index < this.accounts.length; index++) {
      if (this.hasSlot(index, model)) return true;
    }
    return false;
  }

  snapshot() {
    const cooldownMs = this.cooldownLeft();
    const canDispatch = this.active < this.capacityLimit;
    return {
      queued: this.queue.size,
      cooldown_ms: cooldownMs,
      accounts: this.accounts.map((account, index) => ({
        in_flight: account.active,
        ...(account.latency === undefined ? {} : { latency_ms: Math.round(account.latency) }),
        available: canDispatch && (Object.keys(adapters) as Model[]).some(model => this.hasSlot(index, model)),
      })),
    };
  }

  private wake() {
    // Acordar todos é necessário porque o primeiro da fila pode ser de um modelo
    // que ainda está no limite. Os waiters só saem do conjunto no `finally` da
    // própria espera; removê-los aqui abriria uma janela para perder um wake.
    for (const waiter of this.queue) waiter.wake();
  }

  private soonestCooldownLeft() {
    const now = Date.now();
    let soonest = Infinity;
    for (const account of this.accounts) {
      if (account.paused || !this.transportEnabled(account.tier === 1)) continue;
      const left = account.until - now;
      if (left > 0 && left < soonest) soonest = left;
    }
    return Number.isFinite(soonest) ? soonest : 0;
  }

  private cooldownLeft(model?: AnyModel) {
    const now = Date.now();
    let activeEnabled = 0;
    let soonest = Infinity;
    for (const [index, account] of this.accounts.entries()) {
      if (account.paused || !this.transportEnabled(account.tier === 1)) continue;
      if (model !== undefined && !this.supports(index, model)) continue;
      activeEnabled++;
      const left = account.until - now;
      if (left <= 0) return 0;
      if (left < soonest) soonest = left;
    }
    return activeEnabled > 0 && Number.isFinite(soonest) ? soonest : 0;
  }

  private accountLeft(index: number) {
    return Math.max(0, (this.accounts[index]?.until ?? 0) - Date.now());
  }

  cooldown(ms: number, index?: number) {
    const until = Date.now() + ms;
    // Um 429/529 coloca apenas a conta/chave atingida em cooldown para não parar outras contas livres.
    if (index === undefined) {
      for (const account of this.accounts) account.until = Math.max(account.until, until);
    } else if (this.accounts[index]) {
      this.accounts[index].until = Math.max(this.accounts[index].until, until);
    }
    if (this.cooldownTimer) clearTimeout(this.cooldownTimer);
    const soonest = this.soonestCooldownLeft();
    if (soonest > 0) {
      // Desperta waiters assim que a primeira conta sair do cooldown.
      this.cooldownTimer = setTimeout(() => {
        this.cooldownTimer = undefined;
        this.wake();
      }, Math.min(soonest + 1, 2_147_483_647));
      (this.cooldownTimer as any).unref?.();
    } else {
      this.cooldownTimer = undefined;
    }
    this.wake();
  }

  retryAfter() {
    return Math.max(1, Math.ceil(this.cooldownLeft() / 1_000));
  }

  async waitForCooldown(signal: AbortSignal, index?: number) {
    for (;;) {
      const left = index === undefined ? this.soonestCooldownLeft() : this.accountLeft(index);
      if (left <= 0) return;
      await sleep(Math.min(left, 2_147_483_647), signal);
    }
  }

  private transferSlot(fromIndex: number, model: AnyModel, exclude: ReadonlySet<number>, preferTier?: number, onlyTier = false): number | null {
    const preferredTiers = preferTier !== undefined ? (onlyTier ? [preferTier] : [preferTier, preferTier === 1 ? 0 : 1]) : undefined;
    const nextIndex = this.findAvailableAccount(model, exclude, preferredTiers, true);
    if (nextIndex === -1 || nextIndex === fromIndex) return null;

    const current = this.accounts[fromIndex];
    const next = this.accounts[nextIndex];
    current.active = Math.max(0, current.active - 1);
    current.perModel.set(model, Math.max(0, (current.perModel.get(model) ?? 1) - 1));
    if (this.retiring.delete(fromIndex) && current.active === 0) this.retired?.(fromIndex);

    this.next = (nextIndex + 1) % this.accounts.length;
    this.markPicked(nextIndex, model);
    next.active++;
    next.perModel.set(model, (next.perModel.get(model) ?? 0) + 1);
    this.wake();
    return nextIndex;
  }

  async enter(model: AnyModel, signal: AbortSignal): Promise<GateLease> {
    const deadline = Date.now() + this.maxWait;
    let index: number;
    for (;;) {
      if (signal.aborted) throw abortError(signal);
      if (!this.accounts.length) throw new UpstreamError(503, "Adicione uma conta para gerar respostas.");
      if (this.mode !== "both" && !this.accounts.some((account, idx) =>
        this.transportEnabled(account.tier === 1) && this.supports(idx, model))) {
        throw new UpstreamError(503, "A origem selecionada não oferece este modelo.");
      }
      const circuitError = this.circuitError(model);
      if (circuitError) throw circuitError;
      index = this.findAvailableAccount(model);
      if (index !== -1) break;
      const remaining = deadline - Date.now();
      const cooldown = this.cooldownLeft(model);
      if (cooldown > 0 && cooldown >= remaining) {
        throw new BusyError(Math.ceil(cooldown / 1_000), "As origens deste modelo estão em cooldown.");
      }
      if (Date.now() >= deadline) {
        throw new BusyError(this.retryAfter(), "O Playground não atendeu a requisição dentro do tempo da fila.");
      }
      if (this.queue.size >= this.capacity) {
        throw new BusyError(this.retryAfter(), "O Playground está com a fila cheia.");
      }
      const waiter: Waiter = { wake: () => {} };
      let timer: ReturnType<typeof setTimeout> | undefined;
      let expired = false;
      const onAbort = () => waiter.wake();
      try {
        await new Promise<void>(resolve => {
          waiter.wake = resolve;
          this.queue.add(waiter);
          const wait = cooldown || remaining;
          timer = setTimeout(() => { expired = Date.now() >= deadline; resolve(); }, Math.min(wait, 2_147_483_647));
          signal.addEventListener("abort", onAbort, { once: true });
        });
      } finally {
        if (timer) clearTimeout(timer);
        signal.removeEventListener("abort", onAbort);
        this.queue.delete(waiter);
      }
      if (expired) {
        throw new BusyError(this.retryAfter(), "O Playground não atendeu a requisição dentro do tempo da fila.");
      }
    }
    const circuit = this.circuits.get(model);
    const recoveryProbe = Boolean(circuit?.until);
    if (recoveryProbe && circuit) circuit.probing = true;
    let currentIndex = index;
    const firstAccount = this.accounts[currentIndex];
    this.next = (currentIndex + 1) % this.accounts.length;
    this.markPicked(currentIndex, model);
    this.active++;
    firstAccount.active++;
    firstAccount.perModel.set(model, (firstAccount.perModel.get(model) ?? 0) + 1);
    let released = false;
    return {
      get index() { return currentIndex; },
      recoveryProbe,
      switchAccount: (exclude: ReadonlySet<number>, preferTier?: number, onlyTier = false) => {
        if (released || recoveryProbe || this.circuitError(model, "active")) return null;
        const nextIndex = this.transferSlot(currentIndex, model, exclude, preferTier, onlyTier);
        if (nextIndex !== null) currentIndex = nextIndex;
        return nextIndex;
      },
      release: () => {
        if (released) return;
        released = true;
        if (recoveryProbe && circuit) circuit.probing = false;
        const account = this.accounts[currentIndex];
        this.active = Math.max(0, this.active - 1);
        if (account) {
          account.active = Math.max(0, account.active - 1);
          account.perModel.set(model, Math.max(0, (account.perModel.get(model) ?? 1) - 1));
          if (this.retiring.delete(currentIndex) && account.active === 0) this.retired?.(currentIndex);
        }
        this.wake();
      },
    };
  }
}
