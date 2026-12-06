import { type ChildProcess, execFile, execFileSync } from "node:child_process"
import { EventEmitter } from "node:events"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type {
    AutorouterCompleteEvent,
    AutorouterErrorEvent,
    AutorouterEvent,
    AutorouterProgressEvent,
    GenericLocalAutorouter,
    SimpleRouteJson,
    SimplifiedPcbTrace,
} from "tscircuit"
import { type Design, toDsn } from "./dsn"
import { toTraces } from "./ses"

export type OxitraceOptions = {
    binary?: string
    args?: string[]
}

type Listener =
    | ((e: AutorouterCompleteEvent) => void)
    | ((e: AutorouterErrorEvent) => void)
    | ((e: AutorouterProgressEvent) => void)

type Job = { dir: string, design: Design, args: string[], ses: string }

export class OxitraceAutorouter implements GenericLocalAutorouter {

    input: SimpleRouteJson

    isRouting = false

    private options: OxitraceOptions

    private events = new EventEmitter()

    private child?: ChildProcess

    private traces?: SimplifiedPcbTrace[]

    constructor(input: SimpleRouteJson, options: OxitraceOptions = {}) {
        this.input = input
        this.options = options
    }

    on(event: "complete", cb: (e: AutorouterCompleteEvent) => void): void
    on(event: "error", cb: (e: AutorouterErrorEvent) => void): void
    on(event: "progress", cb: (e: AutorouterProgressEvent) => void): void
    on(event: AutorouterEvent["type"], cb: Listener) {
        this.events.on(event, cb)
    }

    start() {
        if (this.isRouting) return

        this.isRouting = true
        this.progress(0)

        const job = this.prepare()

        this.child = execFile(this.binary(), job.args, { maxBuffer: 64 * 1024 * 1024 }, err => {
            this.child = undefined

            if (!this.isRouting) return cleanup(job)

            this.isRouting = false

            try {
                if (err) throw err

                const traces = this.finish(job)

                this.progress(1)
                this.events.emit("complete", { type: "complete", traces })
            } catch (e) {
                const error = e instanceof Error ? e : new Error(String(e))

                if (this.events.listenerCount("error")) this.events.emit("error", { type: "error", error })
            }
        })
    }

    stop() {
        this.isRouting = false
        this.child?.kill()
    }

    solveSync() {
        if (this.traces) return this.traces

        const job = this.prepare()

        try {
            execFileSync(this.binary(), job.args, { stdio: "ignore" })
        } catch (e) {
            cleanup(job)
            throw e
        }

        return this.finish(job)
    }

    getOutputSimpleRouteJson() {
        return this.traces ? { ...this.input, traces: [...(this.input.traces ?? []), ...this.traces] } : undefined
    }

    private binary() {
        return this.options.binary ?? process.env.OXT_PATH ?? "oxt"
    }

    private prepare(): Job {
        const dir = mkdtempSync(join(tmpdir(), "oxitrace-"))
        const design = toDsn(this.input)
        const dsn = join(dir, "board.dsn")
        const ses = join(dir, "board.ses")

        writeFileSync(dsn, design.dsn)

        return { dir, design, ses, args: ["--input", dsn, "--output", ses, ...(this.options.args ?? [])] }
    }

    private finish(job: Job) {
        try {
            this.traces = toTraces(readFileSync(job.ses, "utf8"), job.design)

            return this.traces
        } finally {
            cleanup(job)
        }
    }

    private progress(progress: number) {
        this.events.emit("progress", { type: "progress", steps: 0, progress })
    }

}

function cleanup(job: Job) {
    rmSync(job.dir, { recursive: true, force: true })
}

export const createOxitraceAutorouter = (options: OxitraceOptions = {}) => async (srj: SimpleRouteJson) =>
    new OxitraceAutorouter(srj, options)

export const oxitraceAutorouterDefinition = {
    createAutorouter: (srj: SimpleRouteJson, options?: OxitraceOptions) => new OxitraceAutorouter(srj, options),
}
