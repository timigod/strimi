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
  expect(titleSearch('a.t')('Army on Titan')).toBe(false)
  expect(titleSearch('𐐨T')('𐐨 One Two')).toBe(false)
  expect(titleSearch('𐐨T')('𐐨 Two')).toBe(true)
  expect(titleSearch('𐐨T')('𐐨 Two Three')).toBe(false)
})

it('matches punctuation inside a word', () => {
  expect(titleSearch('spiderman')('Spider-Man')).toBe(true)
  expect(titleSearch('spider-man')('Spiderman')).toBe(true)
  expect(titleSearch('oceans eleven')("Ocean's Eleven")).toBe(true)
  expect(titleSearch("ocean's")('Ocean’s Eleven')).toBe(true)
  expect(titleSearch("’")("'")).toBe(true)
  expect(titleSearch("’")("River")).toBe(false)
  expect(titleSearch("’ ’")("'")).toBe(true)
  expect(titleSearch('a.b-c')('a-b.c')).toBe(true)
  expect(titleSearch('rock and roll')('Rock & Roll')).toBe(true)
  expect(titleSearch('&')('and')).toBe(true)
  expect(titleSearch('and')('R&B')).toBe(false)
  expect(titleSearch('and')('R&')).toBe(false)
  expect(titleSearch('and')('&B')).toBe(false)
  expect(titleSearch('...')('River')).toBe(false)
  expect(titleSearch('abc')('A.b:cd')).toBe(true)
  expect(titleSearch('bcd')('A.b:cd')).toBe(true)
  expect(titleSearch('ab')('A ... B C')).toBe(false)
})

it('matches two letters at word boundaries and in compact initials', () => {
  for (const title of ['Spider-Man', 'The Amazing Spider-Man', 'Ant-Man']) {
    expect(titleSearch('ma')(title)).toBe(true)
  }
  expect(titleSearch('me')('X-Men')).toBe(true)
  expect(titleSearch('wa')('Star-Wars')).toBe(true)
  expect(titleSearch('bl')('Scream:Bloodlines')).toBe(true)
  expect(titleSearch('et')('E.T. the Extra-Terrestrial')).toBe(true)
  expect(titleSearch('et')('Pet Shop')).toBe(false)
  expect(titleSearch('ma')('The Matrix')).toBe(true)
  expect(titleSearch('br')('Breaking Bad')).toBe(true)
  expect(titleSearch('a.t')('Attack on Titan')).toBe(true)
  expect(titleSearch('et')('Pokémon Detective Pikachu')).toBe(false)
})

it('matches complete short words, collapsed spaces and numbered sequels', () => {
  for (const [query, title] of [
    ['ET', 'E.T. the Extra-Terrestrial'], ['et', 'One:ET!'], ['bladerunner', 'Blade Runner'],
    ['ab cd', 'Xab-cdy'], ['abcd', 'Ab Cd'], ['godfather 2', 'The Godfather Part II'],
    ['dune part 2', 'Dune: Part II'], ['XI', 'Chapter 11'], ['11', 'Chapter XI'],
    ['1', 'Chapter I'], ['4', 'Chapter IV'], ['5', 'Chapter V'], ['8', 'Chapter VIII'],
    ['9', 'Chapter IX'], ['14', 'Chapter XIV'], ['19', 'Chapter XIX'], ['20', 'Chapter XX'],
    ['abc', 'A.bcd Two'], ['21', 'Chapter 21'], ['a.', 'A Man'], ['𐐨bcd', '𐐨b Cd'],
  ] as const) expect(titleSearch(query)(title), query).toBe(true)
  for (const [query, title] of [
    ['ET', 'Pokémon Detective Pikachu'], ['et', 'Pet Shop'], ['abc', 'Ab C'],
    ['𐐨bc', '𐐨b C'], ['21', 'Chapter XXI'], ['XI', 'Chapter 12'], ['11', 'Chapter IX'],
    ['0x10', 'XVI'], ['1e1', 'X'], ['00', '0'], ['0', 'Part I'], ['dune part 2', 'Dune: Part III'], ['xx', 'Chapter 10'],
  ] as const) expect(titleSearch(query)(title), query).toBe(false)
})

it('allows one edit within long words including a swapped first pair', () => {
  for (const [query, title] of [
    ['the offce', 'The Office'], ['intersteller', 'Interstellar'], ['ofifice', 'Office'],
    ['offiec', 'Office'], ['fofice', 'Office'], ['abcd', 'abxd'], ['acbd', 'abcd'],
    ['abce', 'abcde'], ['abcde', 'abce'], ['abcd', 'abcx'], ['abczd', 'abcd'],
  ] as const) expect(titleSearch(query)(title), query).toBe(true)
  for (const [query, title] of [
    ['offce', 'Officer'], ['xoffice', 'Office'], ['xffice', 'Office'],
    ['fofize', 'Office'], ['abc', 'abdc'], ['abdc', 'abc'], ['1234', '1235'],
    ['abxd', 'abcy'], ['axby', 'abcd'], ['acxd', 'abcd'], ['axbd', 'abcd'],
    ['abcde', 'abdcx'], ['abcde', 'acbxd'], ['abcde', 'abbec'], ['abcd', 'axdc'],
  ] as const) expect(titleSearch(query)(title), query).toBe(false)
})

it('the displayed year can accompany a title or alias', () => {
  for (const [query, name, year] of [
    ['parasite 2019', 'Parasite', '2019'],
    ['matrix 1999', 'The Matrix', '1999'],
    ['amelie (2001)', 'Amélie', '2001'],
    ['se7en 1995', 'Se7en', '1995'],
    ['godfather 1974', 'The Godfather Part II', '1974'],
  ] as const) {
    const matches = titleSearch(query)
    expect(matches(name, year)).toBe(true)
    expect(matches(name, null)).toBe(false)
    expect(matches(name, '2020')).toBe(false)
    expect(matches('River', year)).toBe(false)
  }
})
