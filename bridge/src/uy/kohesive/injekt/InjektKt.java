package uy.kohesive.injekt;

import uy.kohesive.injekt.api.InjektScope;

public final class InjektKt {
    private InjektKt() {
    }

    public static InjektScope getInjekt() {
        return mikeyomibridge.BridgeInjekt.INSTANCE;
    }
}
