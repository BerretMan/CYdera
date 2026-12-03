package fr.cydera.app;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Après un redémarrage du téléphone : reprogramme le contrôle des dépassements s'il était actif. */
public class BootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context ctx, Intent intent) {
        if (Intent.ACTION_BOOT_COMPLETED.equals(intent.getAction()) && Depasse.actif(ctx)) Depasse.planifier(ctx, true);
    }
}
