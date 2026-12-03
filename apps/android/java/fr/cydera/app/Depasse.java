package fr.cydera.app;

import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.time.DayOfWeek;
import java.time.LocalDate;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Notifications de dépassement au classement quand l'appli est fermée.
 *
 * Même logique que le Rust (`cydera_core::depasse`) : on relit le rang sur les 4 périodes, on le compare au relevé
 * précédent (fichier partagé `classement-rangs.json`, même format) et on notifie quand le rang baisse sans que notre
 * temps baisse. L'appli écrit `bg-classement.json` (adresse du serveur, jeton, phrases, libellés) : c'est la seule
 * source des phrases et elle est vide quand le profil n'est pas public. Réveil toutes les ~15 min (Android groupe
 * les réveils : l'heure exacte n'est pas garantie, surtout en veille profonde).
 */
final class Depasse {
    static final String ACTION_CHECK = "fr.cydera.app.DEPASSE_CHECK";
    static final String ACTION_NOTIFY = "fr.cydera.app.DEPASSE_NOTIFY";
    static final String ACTION_SCHEDULE = "fr.cydera.app.DEPASSE_SCHEDULE";
    private static final String CHANNEL = "classement";
    private static final long EVERY_MS = 15 * 60_000L;
    private static final String[] PERIODES = {"day", "week", "month", "semester"};

    private Depasse() {}

    private static File fichier(Context ctx, String nom) {
        return new File(WidgetData.dir(ctx), nom);
    }

    private static JSONObject lire(File f) {
        try (InputStream in = new java.io.FileInputStream(f)) {
            ByteArrayOutputStream o = new ByteArrayOutputStream();
            byte[] b = new byte[4096];
            int n;
            while ((n = in.read(b)) > 0) o.write(b, 0, n);
            return new JSONObject(o.toString("UTF-8"));
        } catch (Exception e) {
            return null;
        }
    }

    private static void ecrire(File f, String texte) {
        File tmp = new File(f.getPath() + ".tmp");
        try (FileOutputStream out = new FileOutputStream(tmp)) {
            out.write(texte.getBytes("UTF-8"));
        } catch (Exception e) {
            tmp.delete();
            return;
        }
        if (!tmp.renameTo(f)) tmp.delete();
    }

    private static PendingIntent reveil(Context ctx) {
        Intent i = new Intent(ctx, DepasseReceiver.class).setAction(ACTION_CHECK);
        return PendingIntent.getBroadcast(ctx, 20, i, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    /** Programme (ou annule) le prochain contrôle dans ~15 min. */
    static void planifier(Context ctx, boolean actif) {
        AlarmManager am = (AlarmManager) ctx.getSystemService(Context.ALARM_SERVICE);
        if (am == null) return;
        if (actif) am.setAndAllowWhileIdle(AlarmManager.RTC, System.currentTimeMillis() + EVERY_MS, reveil(ctx));
        else am.cancel(reveil(ctx));
    }

    static boolean actif(Context ctx) {
        JSONObject cfg = lire(fichier(ctx, "bg-classement.json"));
        return cfg != null && cfg.optBoolean("enabled", false);
    }

    /** Début de la période qui contient `d` (mêmes bornes que `Periode::bornes` côté Rust). */
    static LocalDate debut(String periode, LocalDate d) {
        switch (periode) {
            case "week":
                return d.with(DayOfWeek.MONDAY);
            case "month":
                return d.withDayOfMonth(1);
            case "semester": {
                int m = d.getMonthValue();
                if (m >= 9) return LocalDate.of(d.getYear(), 9, 1);
                if (m == 1) return LocalDate.of(d.getYear() - 1, 9, 1);
                return LocalDate.of(d.getYear(), 2, 1);
            }
            default:
                return d;
        }
    }

    private static JSONObject top(String base, String token, String periode, LocalDate d) throws Exception {
        HttpURLConnection c = (HttpURLConnection) new URL(base + "/top?period=" + periode + "&date=" + d).openConnection();
        c.setConnectTimeout(6000);
        c.setReadTimeout(6000);
        c.setRequestProperty("Authorization", "Bearer " + token);
        try (InputStream in = c.getInputStream()) {
            ByteArrayOutputStream o = new ByteArrayOutputStream();
            byte[] b = new byte[8192];
            int n;
            while ((n = in.read(b)) > 0) o.write(b, 0, n);
            return new JSONObject(o.toString("UTF-8"));
        } finally {
            c.disconnect();
        }
    }

    /** Relit les 4 périodes et notifie les dépassements. Bloquant : à appeler hors du fil principal. */
    static void controler(Context ctx) {
        JSONObject cfg = lire(fichier(ctx, "bg-classement.json"));
        if (cfg == null || !cfg.optBoolean("enabled", false)) return;
        String url = cfg.optString("url", "").replaceAll("/+$", "");
        String token = cfg.optString("token", "");
        // https obligatoire (le trafic en clair est de toute façon interdit par Android pour cette appli).
        if (!url.startsWith("https://") || token.isEmpty()) return;
        File fr = fichier(ctx, "classement-rangs.json");
        JSONObject rangs = lire(fr);
        if (rangs == null) rangs = new JSONObject();
        LocalDate today = LocalDate.now();
        JSONObject labels = cfg.optJSONObject("labels");
        // id du voisin → (nom, libellés des périodes)
        List<String> ids = new ArrayList<>(), noms = new ArrayList<>();
        List<List<String>> libs = new ArrayList<>();
        try {
            for (String p : PERIODES) {
                JSONObject t = top(url, token, p, today);
                String fenetre = debut(p, today).toString();
                JSONObject me = t.optJSONObject("me");
                if (me == null) {
                    rangs.remove(p);
                    continue;
                }
                int rank = me.getInt("rank");
                long secs = me.getLong("secs");
                JSONObject prev = rangs.optJSONObject(p);
                JSONObject ahead = me.optJSONObject("ahead");
                if (prev != null && fenetre.equals(prev.optString("fenetre")) && rank > prev.optInt("rank") && secs >= prev.optLong("secs")
                        && ahead != null) {
                    String id = ahead.getString("id");
                    String lib = labels != null ? labels.optString(p, p) : p;
                    int k = ids.indexOf(id);
                    if (k < 0) {
                        ids.add(id);
                        noms.add(ahead.getString("name"));
                        libs.add(new ArrayList<String>());
                        k = ids.size() - 1;
                    }
                    libs.get(k).add(lib);
                }
                JSONObject nouveau = new JSONObject();
                nouveau.put("fenetre", fenetre);
                nouveau.put("rank", rank);
                nouveau.put("secs", secs);
                rangs.put(p, nouveau);
            }
        } catch (Exception e) {
            // Réseau ou réponse inattendue : on réessaiera au prochain réveil, sans toucher aux relevés déjà faits.
        }
        ecrire(fr, rangs.toString());
        JSONArray phrases = cfg.optJSONArray("phrases");
        if (phrases == null || phrases.length() == 0) return;
        for (int i = 0; i < ids.size() && i < 2; i++) {
            String texte = phrases.optString(new Random().nextInt(phrases.length()), "")
                    .replace("{nom}", noms.get(i)).replace("{periode}", joindre(libs.get(i)));
            if (!texte.isEmpty()) notifier(ctx, "Cydera · classement", texte, ids.get(i).hashCode());
        }
    }

    /** « a », « a et b », « a, b et c » (comme `depasse::libelle` côté Rust). */
    private static String joindre(List<String> l) {
        if (l.size() == 1) return l.get(0);
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < l.size() - 1; i++) sb.append(i > 0 ? ", " : "").append(l.get(i));
        return sb.append(" et ").append(l.get(l.size() - 1)).toString();
    }

    static void notifier(Context ctx, String titre, String texte, int id) {
        NotificationManager nm = (NotificationManager) ctx.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Classement", NotificationManager.IMPORTANCE_DEFAULT));
        Notification n = new Notification.Builder(ctx, CHANNEL)
                .setSmallIcon(R.drawable.ic_notif)
                .setContentTitle(titre)
                .setContentText(texte)
                .setStyle(new Notification.BigTextStyle().bigText(texte))
                .setContentIntent(WidgetData.openApp(ctx, 30))
                .setAutoCancel(true)
                .build();
        nm.notify(id, n);
    }
}
