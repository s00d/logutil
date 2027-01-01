// Writes what the site takes from the sources, so that it never gets old:
//   content/3.reference/2.formats.md   from config/formats.toml
//   content/9.changelog.md             from CHANGELOG.md
//   public/demo.gif                    from assets/img.gif
// Edit the sources, never the generated files.
import { copyFileSync, readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { parse } from 'smol-toml'

const root = fileURLToPath(new URL('../../', import.meta.url))
const docs = `${root}docs/`
const repo = 'https://github.com/s00d/logutil/blob/main/'
const read = (path) => readFileSync(root + path, 'utf8')

function page(path, title, description, source, body) {
  writeFileSync(
    `${docs}content/${path}`,
    `---\ntitle: ${title}\ndescription: ${description}\ngenerated: true\n---\n\n<!-- Generated from ${source} by docs/scripts/generate.mjs. -->\n\n${body.trim()}\n`,
  )
  console.log(`generated content/${path}`)
}

const cell = (text) => text.replace(/\|/g, '\\|').replace(/[<>]/g, (sign) => (sign === '<' ? '&lt;' : '&gt;'))
const rows = parse(read('config/formats.toml')).format.map(({ name, about, program }) => `| \`${name}\` | ${(program ?? []).map((preset) => `\`${preset}\``).join(' ')} | ${cell(about)} |`)
page(
  '3.reference/2.formats.md',
  'Formats',
  'Every format that is recognised without any settings.',
  'config/formats.toml',
  `The format is detected on the first lines of the file. \`--preset NAME\` forces one, \`--list-presets\` prints this list together with
your own formats and those of the nginx and Apache on this machine.

- Docker, compose, Kubernetes, syslog and journald wrappers are taken off first.
- One file may mix formats, and a stack trace stays with its message.
- gzip is unpacked by the program itself; zstd, xz, bzip2 and lz4 by the tools of the same name.
- CSV and TSV with a header and W3C files are read by their header.
- Lines that are not recognised are counted and shown. What a log does not have is not on the screen.

\`--preset\` takes the name or the program; by the program all its formats are tried, for example \`traefik\` and \`traefik_json\`.

| Name | Program | What it reads |
| --- | --- | --- |
${rows.join('\n')}

A log that is not here is one entry in [your own file](/guides/own-format).`,
)

page(
  '9.changelog.md',
  'Changelog',
  'All notable changes to logutil.',
  'CHANGELOG.md',
  // Relative links would lead nowhere on the site.
  read('CHANGELOG.md').replace(/^# .*\n/, '').replace(/\]\((?!https?:|#|\/)([^)]+)\)/g, (_, path) => `](${repo}${path})`),
)

copyFileSync(`${root}assets/img.gif`, `${docs}public/demo.gif`)
