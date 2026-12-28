# Database drivers

`semaform-adbc` connects to databases with [ADBC](https://arrow.apache.org/adbc/) drivers.
A driver is a native library that runs inside the program, with all its rights. So a project
says which drivers it uses, down to the checksum, and no other is loaded.

Drivers can be loaded on Linux and macOS. Windows is not supported.

## Install a driver

The SDK contains no driver and downloads none. Install one with
[`dbc`](https://docs.columnar.tech/dbc/), or put the library into one of the folders where ADBC
looks for drivers:

1. the folders in `ADBC_DRIVER_PATH`
2. `~/Library/Application Support/ADBC/Drivers` on macOS, and `$XDG_CONFIG_HOME/adbc/drivers`
   or `~/.config/adbc/drivers` on Linux
3. `/Library/Application Support/ADBC/Drivers` on macOS, and `/etc/adbc/drivers` on Linux

In each folder, a manifest `<name>.toml` comes before a library `lib<name>.dylib` or
`lib<name>.so`. If the first one that is found is broken or is for another platform, that is an
error. Other folders are not tried then.

Only people who are trusted to choose the project's drivers should be able to write to these
folders. **Do not install or update drivers while a program that uses them is running.** The
system loads a library by its path, and could take another file than the one that was checked.

Each driver has its own license. Whoever installs a driver or ships it with a product has to keep
to that license and its notices. The drivers for Snowflake 1.17.0 and Databricks 0.5.0 that `dbc`
installs say Apache-2.0 in their manifests and come with a `NOTICE`.

## Pin the drivers

Pins say which drivers a project uses. Commit them, and review changes to them like code. The
format is that of `dbc.lock`, so a project with one platform can use that file as it is:

```toml
version = 1

[[drivers]]
name = "databricks"
version = "0.5.0"
platform = "macos_arm64"
checksum = "2194b576b5423f05dd2f54b7ec312b219494d9d2c346f8c793f12d8c4f515d71"
```

| Key | Meaning |
|---|---|
| `name` | The name that connections use |
| `version` | Optional. It is compared if the driver's manifest has one |
| `platform` | Such as `macos_arm64`, `macos_amd64`, `linux_arm64` or `linux_amd64` |
| `checksum` | The SHA-256 of the library file |
| `entrypoint` | Optional, and not part of `dbc.lock`. The function that starts the driver, if it is not `AdbcDriverInit` |

Keep a pins file of your own, for example `drivers.toml`, if the project

- is used on several platforms. `dbc sync` 0.3.1 fails if its lock has the same driver for
  another platform.
- needs an `entrypoint`. `dbc` removes keys that it does not know.

To add an entry, install the driver on that platform and copy the entry from its `dbc.lock`.
Without `dbc`, `shasum -a 256 <library>` gives the checksum. Compare it with one that the
driver's publisher gives, if there is one.

DuckDB is a driver that needs an `entrypoint`, which is `duckdb_adbc_init`. Take it from the
driver's own documentation. Calling a function that does not start an ADBC driver can do
anything. The entrypoint in a driver's manifest is not used, because the checksum does not cover
the manifest.

A pin does not cover the other libraries that a driver loads. It also does not say that a driver
is harmless, only that it is the agreed one.

## Write connections

Connections are different for everyone and can have credentials. Do not commit them.

```toml
version = 1

[connections.dev]
driver = "databricks"
plain = ["uri"]

[connections.dev.options]
uri = "databricks://token:${DATABRICKS_TOKEN}@example.cloud.databricks.com:443/sql/1.0/warehouses/1"

[connections.other]
driver = "snowflake"
path = "/opt/adbc/libadbc_driver_snowflake.so"

[connections.other.options]
username = "${SNOWFLAKE_USER}"
password = "${SNOWFLAKE_PASSWORD}"
```

| Key | Meaning |
|---|---|
| `driver` | The name of a pin. The driver is searched for by this name if there is no `path` |
| `path` | Optional. An absolute path to a library, or to a manifest that ends in `.toml` |
| `options` | What the driver gets. Its documentation says which options there are |
| `plain` | Optional. The options whose text in this file is no secret |

`${NAME}` in an option is replaced by a value that the program looks up, usually the environment
variable of that name. Write `$${` for a `${` that is meant as it is.

**Give each credential a reference of its own.** The program can then find it in messages. In
this example the driver says `invalid password: abc`:

| `uri` | What is shown |
|---|---|
| `example://user:abc@warehouse.example.com` | `invalid password: abc` |
| `example://user:${PASSWORD}@warehouse.example.com` | Nothing. The message is withheld |

In the first row nothing says that `abc` is a password, and it is too short to be recognized as a
part of the option. A variable with the whole URI in it has the same problem.

There are limits: 1 MiB for a file, 256 KiB for an option with its values filled in, and 1 MiB
for all options of a connection together.

## What is kept out of messages

Drivers repeat what they were given, also passwords. So a driver's message is searched before
anyone sees it. Secrets are all values that were looked up, and all options that are not `plain`.
Wherever a message has 4 or more characters in a row in common with a secret, `***` is shown
instead. Upper and lower case of the letters A to Z do not matter. Secrets are also found if the message
has them with percent or backslash escapes, or with one inside the other.

A secret of 1 to 3 characters cannot be replaced sensibly. If a message has one, the whole
message is withheld. So is one of more than 64 KiB. The error still has its code and ADBC's
status.

If too much is replaced, list the options that are no secrets under `plain`. References in them
are secrets nevertheless.

**What can remain:**

- up to 3 characters in a row of a longer secret
- a credential of up to 3 characters that is only a part of an option
- a secret that the driver shows in another way, for example in Base64, escaped three times,
  or with an `ä` changed to `Ä`
- what a driver prints or logs itself
- credentials that a driver reads from its own files or variables

Secrets also stay in the program's memory, which is not wiped. The limit of 64 KiB is for what is
searched and shown. ADBC copies a driver's message and its details before that, whatever their
size. A pinned driver is trusted with that.

## When something fails

Every error has a code that keeps its meaning. `cargo doc -p semaform-adbc --open` shows all of
them. These need more than a corrected file:

| Code | What to do |
|---|---|
| ADB012 | Add a pin for this driver and platform |
| ADB013, ADB014 | Install the pinned driver. Change the pin only if the new one is wanted, and find out why the file is another if nobody updated it |
| ADB015 | Check that the pin names a driver, and whether it needs an `entrypoint` |
| ADB017 | Restart the program. The driver's file was replaced, or something else in the program has loaded it |
