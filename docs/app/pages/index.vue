<script setup lang="ts">
import type { ButtonProps } from '@nuxt/ui'

const { github } = useAppConfig()
const { baseURL } = useRuntimeConfig().app
const { data: page } = await useAsyncData('landing', () => queryCollection('landing').path('/').first())

useSeoMeta({
  title: 'logutil',
  description: page.value?.description,
  ogTitle: 'logutil',
  ogDescription: page.value?.description,
})

const heroLinks: ButtonProps[] = [
  { label: 'Get started', to: '/getting-started/install', size: 'lg', trailingIcon: 'i-lucide-arrow-right' },
  { label: 'GitHub', to: github, target: '_blank', size: 'lg', color: 'neutral', variant: 'outline', icon: 'i-simple-icons-github' },
]

const quickLinks: ButtonProps[] = [
  { label: 'Quick start', to: '/getting-started/quick-start', trailingIcon: 'i-lucide-arrow-right' },
  { label: 'Speed', to: '/reference/speed', color: 'neutral', variant: 'outline' },
]

const features = [
  { icon: 'i-lucide-scan-search', title: 'Any log', description: 'Web servers, proxies, clouds, databases, JSON, logfmt, application logs, archives and streams. The format is detected.', to: '/reference/formats' },
  { icon: 'i-lucide-key-round', title: 'Any field', description: 'API key, user, host, an argument, a value in the body: group by it, filter by it, print its top. Nothing is masked.', to: '/guides/fields-and-filters' },
  { icon: 'i-lucide-gauge', title: 'Gigabytes in seconds', description: '5 GB in 2.5 seconds from a fast SSD; a slower disk sets its own limit. No server, no database, no index files.', to: '/reference/speed' },
  { icon: 'i-lucide-shield-alert', title: 'Attacks and bots', description: 'Signs of attacks, suspicious clients with the reasons, search engines, AI crawlers and scanners.', to: '/guides/bots-and-attacks' },
  { icon: 'i-lucide-terminal', title: 'Screen or console', description: 'The same numbers in an interactive screen, in printed tables, or live like tail -f.', to: '/guides/console' },
  { icon: 'i-lucide-file-cog', title: 'One file of your own', description: 'Formats, bots, attack signs, tabs and default options in .logutil.toml.', to: '/guides/own-format' },
]
</script>

<template>
  <div>
    <UPageHero
      title="Gigabytes of logs, read in seconds"
      description="A terminal analyser that detects the format by itself, counts the whole file and keeps following it."
      :links="heroLinks"
    >
      <img
        :src="`${baseURL}demo.gif`"
        alt="The screen of logutil: overview, clients, heatmap, security and performance"
        width="1240"
        height="720"
        class="w-full rounded-lg ring ring-default"
      />
    </UPageHero>

    <UPageSection>
      <UPageGrid>
        <UPageCard v-for="feature in features" :key="feature.title" v-bind="feature" spotlight />
      </UPageGrid>
    </UPageSection>

    <UPageSection
      title="One line to install, one word to run"
      description="The same line updates it. Without a file name a picker opens."
      orientation="horizontal"
      :links="quickLinks"
    >
      <div class="min-w-0">
        <ContentRenderer v-if="page" :value="page" />
      </div>
    </UPageSection>
  </div>
</template>
