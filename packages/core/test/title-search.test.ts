import { expect, it } from 'vitest'
import { titleSearch } from '../src/title-search.ts'

it('keeps literal matches and requires every search word', () => {
  expect(titleSearch('')('River')).toBe(true)
  expect(titleSearch('  tIt\tÁTT  ')('Attack on Titan')).toBe(true)
  expect(titleSearch('titan missing')('Attack on Titan')).toBe(false)
  expect(titleSearch('eo')('Game of Thrones')).toBe(false)
  expect(titleSearch('pOkEMoN')('Pokémon')).toBe(true)
  expect(titleSearch('ss')('Straße')).toBe(false)
  expect(titleSearch('a')('Game of Thrones')).toBe(true)
  expect(titleSearch('a')('River')).toBe(false)
})

it('finds full initials and runs of at least three initials', () => {
  expect(titleSearch('AOT')('Attack on Titan')).toBe(true)
  expect(titleSearch('a.o.t. tit')('Attack on Titan')).toBe(true)
  expect(titleSearch('got')('Game of Thrones')).toBe(true)
  expect(titleSearch('LOTR')('The Lord of the Rings')).toBe(true)
  expect(titleSearch('lot')('The Lord of the Rings')).toBe(true)
  expect(titleSearch('sm')('Spider-Man')).toBe(true)
  expect(titleSearch('aot')('A.O.T.')).toBe(true)
  expect(titleSearch('É:2')('Été: 2020')).toBe(true)
  expect(titleSearch('ao')('Attack on Titan')).toBe(false)
  expect(titleSearch('a.')('Attack')).toBe(false)
  expect(titleSearch('a.t')('Attack on Titan')).toBe(false)
  expect(titleSearch('𐐨T')('𐐨 One Two')).toBe(false)
  expect(titleSearch('𐐨T')('𐐨 Two')).toBe(true)
  expect(titleSearch('𐐨T')('𐐨 Two Three')).toBe(false)
})
