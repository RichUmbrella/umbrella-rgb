#pragma once
struct DeviceGuardLock {};
struct DeviceGuard { virtual ~DeviceGuard(){} };
struct DeviceGuardManager { DeviceGuardManager(DeviceGuard*){} DeviceGuardLock AwaitExclusiveAccess(){ return {}; } };
