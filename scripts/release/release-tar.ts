import { requireCommand, type CommandRunner } from "./release-types.ts";

/** Keep unchanged regions reusable by G2DT. Older gzip builds still ship a normal full archive. */
export async function writeReleaseTarGz(
  runner: CommandRunner,
  archive: string,
  parent: string,
  stem: string,
  ownerArgs: readonly string[] = [],
): Promise<void> {
  const help = await runner("gzip", ["--help"]);
  const rsyncable = help.exitCode === 0 && help.stdout.includes("--rsyncable");
  if (!rsyncable) process.stderr.write("gzip lacks --rsyncable, using standard tar compression. Large patches will be omitted.\n");
  const compressor = rsyncable ? ["--use-compress-program=gzip -n --rsyncable"] : [];
  await requireCommand(runner, "tar", [
    rsyncable ? "-cf" : "-czf", archive, ...compressor, ...ownerArgs, "-C", parent, stem,
  ], { env: { COPYFILE_DISABLE: "1" } });
}
