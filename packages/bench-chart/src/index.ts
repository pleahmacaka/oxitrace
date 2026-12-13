import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"

import { Resvg } from "@resvg/resvg-js"
import * as hb from "harfbuzzjs"

type Theme = {
    surface: string
    ink: string
    accent: string
    neutral: string
}

const THEMES: Record<"dark" | "light", Theme> = {
    dark: { surface: "#0a0f0d", ink: "#e9efec", accent: "#34d399", neutral: "#5f6b66" },
    light: { surface: "#f8fbf9", ink: "#06140e", accent: "#047857", neutral: "#848f8a" },
}

const TOOLS: Record<string, string> = {
    oxt: "oxitrace",
    fr: "fastroute",
    tsc: "tscircuit",
    topola: "Topola",
}

const WIDTH = 880
const MARGIN = 32
const NAME_COLUMN = 160
const BAR_START = MARGIN + NAME_COLUMN + 16
const BAR_HEIGHT = 24
const ROW_GAP = 12
const RADIUS = 4
const VALUE_GAP = 8
const FAINT = 0.6

const fontDir = join(import.meta.dir, "../node_modules/pretendard/dist/public/static")

class Typeface {

    private font: hb.Font

    private upem: number

    readonly capHeight: number

    constructor(file: string) {
        const face = new hb.Face(new hb.Blob(readFileSync(join(fontDir, file))))

        this.font = new hb.Font(face)
        this.upem = face.upem

        const [glyph] = this.shape("H", false)
        const ys = this.font.glyphToJson(glyph?.id ?? 0).flatMap(c => c.values.filter((_, i) => i % 2 === 1))

        this.capHeight = Math.max(...ys) / this.upem
    }

    private shape(text: string, tabular: boolean) {
        const buffer = new hb.Buffer()
        buffer.addText(text)
        buffer.guessSegmentProperties()
        hb.shape(this.font, buffer, tabular ? [new hb.Feature("tnum")] : [])

        const positions = buffer.getGlyphPositions()

        return buffer.getGlyphInfos().map((g, i) => ({ id: g.codepoint, ...positions[i]! }))
    }

    width(text: string, size: number, tabular = false) {
        return this.shape(text, tabular).reduce((sum, g) => sum + g.xAdvance, 0) * size / this.upem
    }

    path(text: string, size: number, x: number, baseline: number, tabular = false) {
        const scale = size / this.upem
        const round = (v: number) => Math.round(v * 100) / 100
        let pen = 0
        let d = ""

        for (const g of this.shape(text, tabular)) {
            for (const c of this.font.glyphToJson(g.id)) {
                const points = []

                for (let i = 0; i < c.values.length; i += 2) {
                    const px = x + (pen + g.xOffset + c.values[i]!) * scale
                    const py = baseline - (g.yOffset + c.values[i + 1]!) * scale

                    points.push(`${round(px)} ${round(py)}`)
                }

                d += c.type + points.join(" ")
            }

            pen += g.xAdvance
        }

        return d
    }

}

const type = {
    title: new Typeface("Pretendard-Black.otf"),
    metric: new Typeface("Pretendard-ExtraBold.otf"),
    name: new Typeface("Pretendard-SemiBold.otf"),
    value: new Typeface("Pretendard-Bold.otf"),
    note: new Typeface("Pretendard-Regular.otf"),
}

type Row = { tool: string, value?: number, failed?: string }

type Chart = { title: string, caption: string, unit: (v: number) => string, rows: Row[] }

const seconds = new Intl.NumberFormat("en-US", { minimumFractionDigits: 1, maximumFractionDigits: 1 })
const count = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 })

function readTable(file: string) {
    const [head, ...lines] = readFileSync(file, "utf8").trim().split("\n")
    const columns = head!.split("\t")

    return lines.map(line => {
        const cells = line.split("\t")

        return Object.fromEntries(columns.map((c, i) => [c, cells[i] ?? "-"]))
    })
}

function inputOpen(logs: string, board: string) {
    const log = readFileSync(join(logs, `${board}.load.log`), "utf8")
    const done = log.split("\n").find(l => l.includes("done:"))
    const open = done?.split("done:")[1]?.trim().split(" ")[0]

    return Number(open)
}

function wrap(text: string, face: Typeface, size: number, width: number) {
    const lines: string[] = []
    let line = ""

    for (const word of text.split(" ")) {
        const next = line ? `${line} ${word}` : word

        if (line && face.width(next, size) > width) {
            lines.push(line)
            line = word
        } else {
            line = next
        }
    }

    return [...lines, line]
}

function bar(x: number, y: number, w: number) {
    const r = Math.min(RADIUS, w)

    return `M${x} ${y}H${x + w - r}Q${x + w} ${y} ${x + w} ${y + r}V${y + BAR_HEIGHT - r}Q${x + w} ${y + BAR_HEIGHT} ${x + w - r} ${y + BAR_HEIGHT}H${x}Z`
}

function render(theme: Theme, title: string, charts: Chart[], note: string) {
    const ink = (d: string, opacity = 1) =>
        `<path d="${d}" fill="${theme.ink}"${opacity < 1 ? ` fill-opacity="${opacity}"` : ""}/>`
    const parts: string[] = []
    let y = MARGIN

    parts.push(ink(type.title.path(title, 32, MARGIN, y + type.title.capHeight * 32)))
    y += type.title.capHeight * 32 + 40

    for (const chart of charts) {
        parts.push(ink(type.metric.path(chart.title, 20, MARGIN, y + type.metric.capHeight * 20)))
        y += type.metric.capHeight * 20 + 12

        for (const line of wrap(chart.caption, type.note, 13, WIDTH - 2 * MARGIN)) {
            parts.push(ink(type.note.path(line, 13, MARGIN, y + type.note.capHeight * 13), FAINT))
            y += 20
        }

        y += 16

        const labels = chart.rows.map(r => (r.value === undefined ? "" : chart.unit(r.value)))
        const room = Math.max(...labels.map(l => type.value.width(l, 16, true)))
        const span = WIDTH - MARGIN - BAR_START - VALUE_GAP - room
        const top = Math.max(...chart.rows.map(r => r.value ?? 0))
        const rows = [...chart.rows].sort((a, b) => (a.value ?? Infinity) - (b.value ?? Infinity))

        for (const row of rows) {
            const middle = y + BAR_HEIGHT / 2
            const name = TOOLS[row.tool] ?? row.tool
            const nameWidth = type.name.width(name, 16)
            const fill = row.tool === "oxt" ? theme.accent : theme.neutral

            parts.push(ink(type.name.path(name, 16, MARGIN + NAME_COLUMN - nameWidth, middle + type.name.capHeight * 8)))

            if (row.value === undefined) {
                parts.push(ink(type.note.path(row.failed ?? "No result", 16, BAR_START, middle + type.note.capHeight * 8), FAINT))
            } else {
                const w = row.value > 0 ? Math.max(RADIUS, (row.value / top) * span) : 0

                if (w > 0) {
                    parts.push(`<path d="${bar(BAR_START, y, w)}" fill="${fill}"/>`)
                }

                const label = chart.unit(row.value)
                const x = BAR_START + w + (w > 0 ? VALUE_GAP : 0)

                parts.push(ink(type.value.path(label, 16, x, middle + type.value.capHeight * 8, true)))
            }

            y += BAR_HEIGHT + ROW_GAP
        }

        y += 40 - ROW_GAP
    }

    for (const line of wrap(note, type.note, 13, WIDTH - 2 * MARGIN)) {
        parts.push(ink(type.note.path(line, 13, MARGIN, y + type.note.capHeight * 13), FAINT))
        y += 20
    }

    const height = Math.ceil(y - 20 + type.note.capHeight * 13 + MARGIN)

    return [
        `<svg xmlns="http://www.w3.org/2000/svg" width="${WIDTH}" height="${height}" viewBox="0 0 ${WIDTH} ${height}" role="img">`,
        `<title>${title}</title>`,
        `<rect width="${WIDTH}" height="${height}" rx="16" fill="${theme.surface}"/>`,
        ...parts,
        "</svg>",
    ].join("\n")
}

const args = process.argv.slice(2)
const extra = args.find(a => a.startsWith("--note="))?.slice("--note=".length)
const [logs, out, png, ...inputs] = args.filter(a => !a.startsWith("--note="))

if (!logs || !out || !png || inputs.length === 0) {
    console.error("usage: bun run chart [--note=TEXT] LOG_DIR SVG_DIR PNG_FILE TABLE.tsv=RUNS...")
    process.exit(1)
}

const runs = new Map<string, number>()
const boards = new Map<string, Record<string, string>>()

for (const input of inputs) {
    const [file, times = "1"] = input.split("=")
    const table = readTable(file!)

    for (const row of table) {
        boards.set(row.board!, { ...boards.get(row.board!), ...row })
    }

    for (const column of Object.keys(table[0] ?? {})) {
        const tool = column.endsWith("_open") && !column.startsWith("oxt_s_at") ? column.slice(0, -5) : undefined

        if (tool && tool !== "oxt") {
            runs.set(tool, Number(times))
        }
    }

    runs.set("oxt", Math.max(runs.get("oxt") ?? 0, Number(times)))
}

const tools = ["oxt", ...runs.keys()].filter((t, i, all) => all.indexOf(t) === i)
const rows = [...boards.values()]
const num = (v: string | undefined) => (v === undefined || v === "-" ? undefined : Number(v))

const open: Row[] = tools.map(tool => ({
    tool,
    value: rows.reduce((sum, r) => sum + (num(r[`${tool}_open`]) ?? inputOpen(logs, r.board!)), 0),
}))

const fastroute: Row[] = [
    { tool: "oxt", value: rows.reduce((sum, r) => sum + (num(r.oxt_s_at_fr_open) ?? NaN), 0) },
    { tool: "fr", value: rows.reduce((sum, r) => sum + (num(r.fr_s) ?? NaN), 0) },
]

const grouped = new Map<number, string[]>()

for (const tool of tools) {
    const n = runs.get(tool)!

    grouped.set(n, [...(grouped.get(n) ?? []), TOOLS[tool] ?? tool])
}

const runText = [...grouped]
    .map(([n, names]) => `${names.join(", ")}: ${n === 1 ? "1 run" : `median of ${n} runs`} per board.`)
    .join(" ")

const charts: Chart[] = [
    {
        title: "Time to match fastroute",
        caption: `Lower is better. Seconds until oxitrace reaches fastroute's final open count, against fastroute's full run.`,
        unit: v => `${seconds.format(v)} s`,
        rows: fastroute,
    },
    {
        title: "Open connections left",
        caption: "Lower is better. Connections each tool leaves unrouted.",
        unit: v => count.format(v),
        rows: open,
    },
]

const note = `AMD Ryzen 7 3700X, 8 cores, 16 threads, NixOS. Totals over ${rows.length} boards from the Freerouting benchmark fixtures, 30 minute limit per board. ${runText} A run that fails counts every connection on its board as open.${extra ? ` ${extra}` : ""}`
const title = `Routing ${rows.length} benchmark boards`

mkdirSync(out, { recursive: true })

for (const [name, theme] of Object.entries(THEMES)) {
    writeFileSync(join(out, `bench-${name}.svg`), render(theme, title, charts, note))
}

const image = new Resvg(render(THEMES.dark, title, charts, note), { fitTo: { mode: "zoom", value: 2 } }).render().asPng()

mkdirSync(dirname(png), { recursive: true })
writeFileSync(png, image)
