package com.rustdive.app;

import android.os.ParcelFileDescriptor;

interface IShizukuShellService {
    void destroy() = 16777114;
    String exec(String command) = 1;
    ParcelFileDescriptor execStream(String command) = 2;
}
