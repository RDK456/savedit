# Builds a BinaryFormatter save (make) or deserializes an edited one (verify) with real .NET.
param([string]$mode, [string]$dir)
$dll = Join-Path $dir 'savetest.dll'
if ($mode -eq 'make') {
  Add-Type -OutputAssembly $dll -OutputType Library -TypeDefinition @'
using System; using System.IO; using System.Collections.Generic;
using System.Runtime.Serialization.Formatters.Binary;
[Serializable] public class Item { public string Name; public int Count; }
[Serializable] public class SaveData {
  public int Gold; public string PlayerName; public float Speed; public bool Flag; public long Big; public double D;
  public char C; public decimal Dec; public List<Item> Items; public Item Shared; public Item Shared2;
  public int[] Ints; public string[] Strs; public byte[] Bytes; public Dictionary<string, int> Dict; public string Nothing;
}
public static class T {
  static T() { AppDomain.CurrentDomain.AssemblyResolve += (s, e) => e.Name.StartsWith("savetest") ? typeof(T).Assembly : null; }
  public static void Write(string p) {
    var it = new Item { Name = "sword", Count = 1 };
    var d = new SaveData { Gold = 1500, PlayerName = "Hero", Speed = 1.5f, Flag = true, Big = 1L << 40, D = 0.25, C = 'x', Dec = 12.5m,
      Items = new List<Item> { it, new Item { Name = "potion", Count = 3 } }, Shared = it, Shared2 = it,
      Ints = new[] { 1, 2, 3 }, Strs = new[] { "a", null, "c" }, Bytes = new byte[] { 1, 2 }, Dict = new Dictionary<string, int> { { "k", 7 } } };
    using (var f = File.Create(p)) new BinaryFormatter().Serialize(f, d);
  }
  public static string Read(string p) {
    using (var f = File.OpenRead(p)) {
      var d = (SaveData)new BinaryFormatter().Deserialize(f);
      return string.Join("|", d.Gold, d.PlayerName, d.Speed, d.Flag, d.Big, d.Items[1].Name, d.Items[1].Count,
        object.ReferenceEquals(d.Shared, d.Items[0]), d.Shared2.Name, d.Ints[2], d.Strs[2], d.Dict["k"], d.C, d.Dec);
    }
  }
}
'@
  Add-Type -Path $dll
  [T]::Write((Join-Path $dir 'save.dat'))
} else {
  Add-Type -Path $dll
  [T]::Read((Join-Path $dir 'save.dat'))
}
