module Main where
import SelectedEntries

data Fresh = Fresh
instance C Fresh where c _ = 40

main :: IO ()
main = print (c Fresh, runHidden Fresh)
