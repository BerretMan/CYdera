package fr.cydera.app;

import android.content.BroadcastReceiver;
import android.content.Context;

/** Fil du contrôle des dépassements : le réseau ne peut pas passer sur le fil principal du récepteur. */
final class DepasseTravail extends Thread {
    private final Context ctx;
    private final BroadcastReceiver.PendingResult resultat;

    DepasseTravail(Context ctx, BroadcastReceiver.PendingResult resultat) {
        this.ctx = ctx;
        this.resultat = resultat;
    }

    @Override
    public void run() {
        try {
            Depasse.controler(ctx);
        } finally {
            resultat.finish();
        }
    }
}
