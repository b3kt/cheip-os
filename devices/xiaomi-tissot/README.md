# Xiaomi Mi A1 (tissot)

Status: port. Cheip OS 0.6.48 boots on a real phone.

Uses the generic postmarketOS port `qcom-msm8953`, booted by
[lk2nd](https://github.com/msm8916-mainline/lk2nd) (`lk2nd-msm8953.img`) in
the boot slot, with the system image on `userdata`.

## Works

- Display. It stays black without the `tissot-screen` service in the device
  package, which blanks and unblanks the screen before the shell starts.
- USB networking: `ssh cheip@172.16.42.1`.
- Wi-Fi.
- Touch.
- Charging.

## Does not work

- Camera. `kernel/` adds the S5K5E8 front camera (from msm8953-mainline pull
  requests 257 and 266). The kernel builds; it has not been booted.
  No mainline driver was found for the rear sensors.

## Not tested

Bluetooth, audio, modem, GPU, suspend.

## Before installing

Back up `modemst1`, `modemst2`, `fsg`, `fsc`, `persist`, `devinfo` and `boot`.
The stock bootloader must be unlocked. Flashing `userdata` erases the phone;
use a sparse image (`fastboot` could not flash the raw one).

lk2nd does not mark a boot successful, so the slot can run out of retries and
the phone falls back to the other one: `fastboot set_active` puts it back.
