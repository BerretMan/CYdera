# Serveur de classement Cydera

Cloudflare Worker + D1, 100 % gratuit (palier gratuit, URL `*.workers.dev`, aucun domaine).

```bash
cd server
npm test                                   # 10 tests (Node ≥ 22.5, faux D1 sur node:sqlite)
npm i && npx wrangler d1 create cydera-classement   # copier l'id dans wrangler.toml
npx wrangler d1 execute cydera-classement --remote --file=schema.sql
npx wrangler deploy                        # affiche l'URL à mettre dans `classement_url` (config.json)
```

**URL déployée** : `https://cydera-classement.cydera-classement.workers.dev` (valeur par défaut de `classement_url`).

**Vérification de l'adresse** : sans secret, le serveur est en mode « non vérifié » (premier arrivé, pas de reprise
d'un compte). Pour vérifier par mail (Brevo, 300 mails/jour gratuits, expéditeur unique sans domaine) :
`npx wrangler secret put BREVO_API_KEY` et `BREVO_SENDER` dans `[vars]`. Teste d'abord un envoi vers `@etu.cyu.fr`.

**Développement** : `node --experimental-strip-types test/dev-server.ts 8787`, puis
`CYDERA_TEST_URL=http://127.0.0.1:8787 cargo test -p cydera-core --test classement_e2e -- --ignored`.

Vie privée : l'adresse et les jetons ne sont stockés que hachés (SHA-256) ; l'appli n'envoie jamais un aspect masqué
et le serveur le refiltre à la lecture ; `DELETE /me` efface tout.
