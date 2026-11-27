import { createRouter, createWebHashHistory } from 'vue-router'

export const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: '/', name: 'library', component: () => import('./views/LibraryView.vue') },
    { path: '/instance/:id', name: 'instance', component: () => import('./views/InstanceView.vue'), props: true },
    { path: '/gallery', name: 'gallery', component: () => import('./views/GalleryView.vue') },
    { path: '/ai', name: 'ai', component: () => import('./views/AiView.vue') },
    { path: '/settings', name: 'settings', component: () => import('./views/SettingsView.vue'), beforeEnter: (to) => to.hash === '#ai' ? { name: 'ai' } : true },
    { path: '/accounts', name: 'accounts', component: () => import('./views/AccountsView.vue') },
  ],
})
