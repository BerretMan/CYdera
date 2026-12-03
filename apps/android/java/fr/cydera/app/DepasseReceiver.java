package fr.cydera.app;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * Récepteur non exporté : réveil périodique du contrôle des dépassements, programmation demandée par l'appli (JNI),
 * notification demandée par l'appli ouverte.
 */
public class DepasseReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context ctx, Intent intent) {
        String a = intent.getAction();
        if (Depasse.ACTION_NOTIFY.equals(a)) {
            String t = intent.getStringExtra("titre"), b = intent.getStringExtra("texte");
            if (b != null && !b.isEmpty()) Depasse.notifier(ctx, t == null ? "Cydera" : t, b, b.hashCode());
        } else if (Depasse.ACTION_SCHEDULE.equals(a)) {
            Depasse.planifier(ctx, intent.getBooleanExtra("actif", false));
        } else if (Depasse.ACTION_CHECK.equals(a)) {
            if (!Depasse.actif(ctx)) {
                Depasse.planifier(ctx, false);
                return;
            }
            Depasse.planifier(ctx, true); // prochain réveil d'abord : un échec réseau ne casse pas la chaîne
            final PendingResult r = goAsync();
            final Context app = ctx.getApplicationContext();
            new DepasseTravail(app, r).start();
        }
    }
}
