using FH6LocalCryptoTool;

if (args.Length != 2 || !File.Exists(args[0]) || Directory.Exists(args[1]))
{
    Console.Error.WriteLine("Usage: fh6-audio-extract <source archive> <new directory>");
    return 2;
}

try
{
    // This is the mod tool's General asset profile, used by its ZIP extraction command.
    var profile = Fh6Keys.Get("General");
    Fh6ZipArchive.Extract(args[0], args[1], profile.DataKey, profile.MacKey);
    return 0;
}
catch (Exception error)
{
    Console.Error.WriteLine($"Archive extraction failed ({error.GetType().Name}).");
    return 1;
}
