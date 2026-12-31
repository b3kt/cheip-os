# Xiaomi Mi A1 (tissot)

Status: port, not tested on the phone yet.

Uses the generic postmarketOS port `qcom-msm8953`, booted by
[lk2nd](https://github.com/msm8916-mainline/lk2nd) (`lk2nd-msm8953.img`).

## Known

- lk2nd starts from memory (`fastboot boot lk2nd.img`) and reads partitions
  over USB. Booting Linux through it has not been tried.

## Before installing

Back up `modemst1`, `modemst2`, `fsg`, `fsc`, `persist`, `devinfo` and `boot`.
The stock bootloader must be unlocked.
