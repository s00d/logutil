export default defineAppConfig({
  ui: {
    colors: {
      primary: 'sky',
      neutral: 'zinc',
    },
    contentNavigation: {
      slots: {
        // Wrap long titles instead of truncating them.
        linkTitle: 'text-clip whitespace-normal text-pretty text-start',
      },
    },
    contentToc: {
      slots: {
        linkText: 'text-clip whitespace-normal text-pretty',
      },
    },
    prose: {
      codeIcon: {
        toml: 'i-simple-icons-toml',
        'nginx.conf': 'i-simple-icons-nginx',
        bash: 'i-lucide-terminal',
        sh: 'i-lucide-terminal',
        powershell: 'i-lucide-terminal',
      },
      code: {
        base: 'inline px-1 py-px text-[0.875em] font-medium rounded box-decoration-clone wrap-break-word',
        variants: {
          color: {
            neutral: 'border-0 bg-elevated text-highlighted',
          },
        },
      },
      a: { base: '[&>code]:text-primary' },
      h2: { slots: { base: 'mt-12 mb-4' } },
      h3: { slots: { base: 'mt-8 mb-2' } },
      table: {
        slots: {
          root: 'my-6 rounded-lg border border-default',
          base: 'border-collapse',
        },
      },
      thead: { base: 'bg-elevated/60' },
      th: {
        base: 'py-2 px-3 align-bottom text-highlighted border-0 border-b first:border-s-0 border-default whitespace-nowrap',
      },
      td: {
        base: 'py-2 px-3 align-top leading-6 border-0 border-b first:border-s-0 border-default [&_code]:text-[0.8125rem] [&_code]:leading-6',
      },
      tr: { base: '[&:last-child>td]:border-b-0' },
    },
  },
  github: 'https://github.com/s00d/logutil',
  edit: 'https://github.com/s00d/logutil/edit/main/docs/content',
  nav: [
    { label: 'Getting started', to: '/getting-started/install' },
    { label: 'Guides', to: '/guides/screen' },
    { label: 'Reference', to: '/reference/command-line' },
    { label: 'Changelog', to: '/changelog' },
  ],
})
