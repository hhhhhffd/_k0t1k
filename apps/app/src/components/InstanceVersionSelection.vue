<script setup lang="ts">
import type { ClientId, LoaderId } from '../api/types'
import LoaderPicker from './LoaderPicker.vue'
import McVersionList from './McVersionList.vue'

withDefaults(defineProps<{ loadersOnly?: boolean; clearHiddenSelection?: boolean }>(), {
  loadersOnly: false,
  clearHiddenSelection: false,
})
const mcVersion = defineModel<string>('mcVersion', { required: true })
const loader = defineModel<LoaderId | null>('loader', { required: true })
const loaderVersion = defineModel<string>('loaderVersion', { required: true })
const client = defineModel<ClientId | null>('client', { default: null })
</script>

<template>
  <div class="flex min-h-[250px] flex-[3] flex-col"><McVersionList v-model="mcVersion" :clear-hidden-selection="clearHiddenSelection" /></div>
  <div class="flex min-h-[240px] flex-[2] flex-col border-t border-line pt-3">
    <LoaderPicker v-model:loader="loader" v-model:loader-version="loaderVersion" v-model:client="client" :mc-version="mcVersion" :loaders-only="loadersOnly" />
  </div>
</template>
